// Package orbclient is the Orbivisor REST client the Kubernetes components share (design §5): Bearer
// token, pinned cluster CA (sha256 fingerprint), an Orbivisor-Client header naming the component,
// typed API errors, Task waiting bound to a context, label-filtered lists, paging and the cluster
// feature check. It covers only the endpoints the components use; TestClientMatchesTheOpenAPI checks
// them against the server's OpenAPI document.
package orbclient

import (
	"bytes"
	"context"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"sort"
	"strings"
	"time"
)

// Config is how to reach the server (the `config.yaml` of the component Secrets
// `orbivisorctl k8s credentials` writes: url, token, ca_fingerprint, cluster, region).
type Config struct {
	// URL is the API base, e.g. https://node1:8006.
	URL string
	// Token is an API token (Authorization: Bearer).
	Token string
	// CAFingerprint pins the cluster CA ("sha256:<hex>"). The CA is read from GET /cluster/ca when
	// CAPEM is empty and accepted only with this fingerprint.
	CAFingerprint string
	// CAPEM is the cluster CA (PEM). Empty with no fingerprint means the system roots.
	CAPEM string
	// Component is csi, ccm or capi; Version is its build version. They make the Orbivisor-Client
	// header (orbivisor-csi/<version>) the audit log shows.
	Component string
	Version   string
	// HTTPTimeout bounds one request (default 1 minute). Task waits are bound by the caller's context.
	HTTPTimeout time.Duration
}

// Client talks to one Orbivisor cluster.
type Client struct {
	base  string
	token string
	agent string
	http  *http.Client
	// Poll is the Task polling interval.
	Poll time.Duration
}

// New makes a client. With a fingerprint and no CA it reads the cluster CA once (unverified) and
// refuses it unless the fingerprint matches.
func New(cfg Config) (*Client, error) {
	u, err := url.Parse(strings.TrimRight(cfg.URL, "/"))
	if err != nil || u.Host == "" || (u.Scheme != "https" && u.Scheme != "http") {
		return nil, fmt.Errorf("url %q is not an http(s) URL", cfg.URL)
	}
	if cfg.Token == "" {
		return nil, errors.New("no token")
	}
	timeout := cfg.HTTPTimeout
	if timeout == 0 {
		timeout = time.Minute
	}
	caPEM := cfg.CAPEM
	if cfg.CAFingerprint != "" {
		want, err := parseFingerprint(cfg.CAFingerprint)
		if err != nil {
			return nil, err
		}
		if caPEM == "" {
			if caPEM, err = fetchCA(u.String(), timeout); err != nil {
				return nil, err
			}
		}
		got, err := Fingerprint(caPEM)
		if err != nil {
			return nil, fmt.Errorf("the cluster CA: %w", err)
		}
		if g, _ := parseFingerprint(got); !bytes.Equal(g, want) {
			return nil, fmt.Errorf("the cluster CA's fingerprint is %s, not %s (ca_fingerprint)", got, cfg.CAFingerprint)
		}
	}
	tlsConfig := &tls.Config{MinVersion: tls.VersionTLS12}
	if caPEM != "" {
		pool := x509.NewCertPool()
		if !pool.AppendCertsFromPEM([]byte(caPEM)) {
			return nil, errors.New("the cluster CA holds no PEM certificate")
		}
		tlsConfig.RootCAs = pool
	}
	component, version := cfg.Component, cfg.Version
	if component == "" {
		component = "k8s"
	}
	if version == "" {
		version = "dev"
	}
	return &Client{
		base:  u.String() + "/api/v1",
		token: cfg.Token,
		agent: "orbivisor-" + component + "/" + version,
		http: &http.Client{
			Transport: &http.Transport{TLSClientConfig: tlsConfig, Proxy: http.ProxyFromEnvironment},
			Timeout:   timeout,
		},
		Poll: 500 * time.Millisecond,
	}, nil
}

// Agent is the Orbivisor-Client header value.
func (c *Client) Agent() string { return c.agent }

func parseFingerprint(fp string) ([]byte, error) {
	h := strings.TrimPrefix(strings.ToLower(strings.TrimSpace(fp)), "sha256:")
	h = strings.ReplaceAll(h, ":", "")
	b, err := hex.DecodeString(h)
	if err != nil || len(b) != sha256.Size {
		return nil, fmt.Errorf("ca_fingerprint %q is not sha256:<64 hex digits>", fp)
	}
	return b, nil
}

// fetchCA reads GET /api/v1/cluster/ca without verifying the server (the caller checks the fingerprint).
func fetchCA(base string, timeout time.Duration) (string, error) {
	h := &http.Client{
		Timeout: timeout,
		Transport: &http.Transport{
			TLSClientConfig: &tls.Config{InsecureSkipVerify: true}, //nolint:gosec // pinned by fingerprint
		},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	resp, err := h.Get(base + "/api/v1/cluster/ca")
	if err != nil {
		return "", fmt.Errorf("cannot read the cluster CA: %w", err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return "", fmt.Errorf("cannot read the cluster CA: %s", resp.Status)
	}
	b, err := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
	return string(b), err
}

// Fingerprint is the "sha256:<hex>" fingerprint of the one certificate in pemText. Bundles are
// refused: the TLS pool trusts every certificate it holds, so pinning only the first would let a man
// in the middle append his own CA.
func Fingerprint(pemText string) (string, error) {
	var der []byte
	rest := []byte(pemText)
	for {
		block, r := pem.Decode(rest)
		if block == nil {
			break
		}
		rest = r
		if block.Type != "CERTIFICATE" || der != nil {
			return "", errors.New("must be exactly one PEM certificate")
		}
		der = block.Bytes
	}
	if der == nil {
		return "", errors.New("no PEM certificate")
	}
	if len(bytes.TrimSpace(rest)) != 0 {
		return "", errors.New("must be exactly one PEM certificate (trailing data)")
	}
	sum := sha256.Sum256(der)
	return "sha256:" + hex.EncodeToString(sum[:]), nil
}

// LabelQuery is the ?label=k=v filter of a list (all must match), in key order.
func LabelQuery(labels map[string]string) url.Values {
	if len(labels) == 0 {
		return nil
	}
	keys := make([]string, 0, len(labels))
	for k := range labels {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	q := url.Values{}
	for _, k := range keys {
		q.Add("label", k+"="+labels[k])
	}
	return q
}

// do sends one request. A 404 is an *Error with code not_found (IsNotFound). status is the answer's
// HTTP status (also on errors).
func (c *Client) do(ctx context.Context, method, path string, query url.Values, body, out any) (int, error) {
	var rd io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return 0, err
		}
		rd = bytes.NewReader(b)
	}
	target := c.base + path
	if len(query) > 0 {
		target += "?" + query.Encode()
	}
	req, err := http.NewRequestWithContext(ctx, method, target, rd)
	if err != nil {
		return 0, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	req.Header.Set("Accept", "application/json")
	req.Header.Set("Orbivisor-Client", c.agent)
	req.Header.Set("Authorization", "Bearer "+c.token)
	resp, err := c.http.Do(req)
	if err != nil {
		return 0, &TransportError{Err: err}
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(io.LimitReader(resp.Body, 64<<20))
	if err != nil {
		return resp.StatusCode, &TransportError{Err: err}
	}
	if resp.StatusCode >= 300 {
		e := &Error{Status: resp.StatusCode}
		if json.Unmarshal(data, e) != nil || e.Message == "" {
			e.Message = strings.TrimSpace(string(data))
		}
		if e.Code == "" && resp.StatusCode == http.StatusNotFound {
			e.Code = CodeNotFound
		}
		return resp.StatusCode, e
	}
	if out == nil || len(data) == 0 {
		return resp.StatusCode, nil
	}
	if err := json.Unmarshal(data, out); err != nil {
		return resp.StatusCode, fmt.Errorf("%s %s: bad answer: %w", method, path, err)
	}
	return resp.StatusCode, nil
}

// Get reads any API path into out.
func (c *Client) Get(ctx context.Context, path string, query url.Values, out any) error {
	_, err := c.do(ctx, http.MethodGet, path, query, nil, out)
	return err
}

// Send makes any API request (method, path under /api/v1, JSON body) into out.
func (c *Client) Send(ctx context.Context, method, path string, body, out any) error {
	_, err := c.do(ctx, method, path, nil, body, out)
	return err
}

// seg escapes one path segment.
func seg(s string) string { return url.PathEscape(s) }

// list is a list answer.
type list[T any] struct {
	Items []T `json:"items"`
}
