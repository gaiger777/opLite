//go:build e2e

package e2e

import (
	"bufio"
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// env is the test's configuration (E2E_* variables).
type env struct {
	// Orbivisor: an administrator's API token for the checks and the cleanup
	URL, Token, CAFingerprint string
	// Cluster is the workload cluster's name (the fence label value); the fence check makes <Cluster>-b
	Cluster string
	// Template, Pool, Network (SDN, the nodes' NIC), LBNetwork (SDN network of the VIPs — the nodes'
	// by default), LBFolder (network folder of the load balancers), ExternalNetwork (provider network of
	// the external VIPs; empty: internal VIPs only — then this host must reach the SDN network)
	Template, Pool, Network, LBNetwork, LBFolder, ExternalNetwork string
	KubernetesVersion                                             string
	// MgmtKubeconfig empty: the test makes a kind cluster (KIND_NODE_IMAGE of versions.env)
	MgmtKubeconfig string
	// CAPIImageArchive is `docker save` of orbivisor-capi:<ImageTag>, loaded into kind (empty: the
	// management cluster pulls ORBIVISOR_CAPI_IMAGE itself)
	CAPIImageArchive string
	ImageTag         string
	// NodeImagesURL is an http URL of `docker save` of orbivisor-csi, orbivisor-csi-node and
	// orbivisor-ccm (the images are not published): every node imports it before kubeadm.
	NodeImagesURL string
	CNIManifest   string
	PodCIDR       string
	// ClusterTimeout bounds the workload cluster's coming up (design §15.1: 60 minutes under TCG)
	ClusterTimeout time.Duration
	// Step bounds one step after that (pods, PVCs, scaling)
	Step time.Duration
	// Machine sizes (ORBIVISOR_{CONTROL_PLANE,WORKER}_{VCPUS,MEMORY_MIB,DISK_GIB}); empty: the template's
	Sizes map[string]string
	// Keep leaves everything for a look (no cleanup)
	Keep bool
	// workloadsDeleted: deleteWorkloads passed (the cleanup need not reach the deleted cluster)
	workloadsDeleted bool

	dir      string // scratch: kubeconfigs, the clusterctl repository
	versions map[string]string
}

func getenv(k, def string) string {
	if v := os.Getenv(k); v != "" {
		return v
	}
	return def
}

func loadEnv(t *testing.T) *env {
	t.Helper()
	e := &env{
		URL:              os.Getenv("E2E_ORBIVISOR_URL"),
		Token:            os.Getenv("E2E_ORBIVISOR_TOKEN"),
		CAFingerprint:    os.Getenv("E2E_ORBIVISOR_CA_FINGERPRINT"),
		Cluster:          getenv("E2E_CLUSTER", "e2e"),
		Template:         os.Getenv("E2E_TEMPLATE"),
		Pool:             os.Getenv("E2E_POOL"),
		Network:          os.Getenv("E2E_NETWORK"),
		LBNetwork:        os.Getenv("E2E_LB_NETWORK"),
		LBFolder:         os.Getenv("E2E_LB_FOLDER"),
		ExternalNetwork:  os.Getenv("E2E_EXTERNAL_NETWORK"),
		MgmtKubeconfig:   os.Getenv("E2E_MGMT_KUBECONFIG"),
		CAPIImageArchive: os.Getenv("E2E_CAPI_IMAGE_ARCHIVE"),
		ImageTag:         getenv("E2E_IMAGE_TAG", "e2e"),
		NodeImagesURL:    os.Getenv("E2E_NODE_IMAGES_URL"),
		CNIManifest:      getenv("E2E_CNI_MANIFEST", "https://github.com/flannel-io/flannel/releases/latest/download/kube-flannel.yml"),
		PodCIDR:          getenv("E2E_POD_CIDR", "10.244.0.0/16"),
		Keep:             os.Getenv("E2E_KEEP") == "1",
		Sizes:            map[string]string{},
	}
	var missing []string
	for k, v := range map[string]string{
		"E2E_ORBIVISOR_URL": e.URL, "E2E_ORBIVISOR_TOKEN": e.Token, "E2E_TEMPLATE": e.Template,
		"E2E_POOL": e.Pool, "E2E_NETWORK": e.Network, "E2E_LB_FOLDER": e.LBFolder,
	} {
		if v == "" {
			missing = append(missing, k)
		}
	}
	if len(missing) > 0 {
		t.Skipf("the e2e needs %s (docs/guide/kubernetes.md)", strings.Join(missing, ", "))
	}
	if e.LBNetwork == "" {
		e.LBNetwork = e.Network
	}
	var err error
	if e.ClusterTimeout, err = time.ParseDuration(getenv("E2E_CLUSTER_TIMEOUT", "60m")); err != nil {
		t.Fatalf("E2E_CLUSTER_TIMEOUT: %v", err)
	}
	if e.Step, err = time.ParseDuration(getenv("E2E_STEP_TIMEOUT", "20m")); err != nil {
		t.Fatalf("E2E_STEP_TIMEOUT: %v", err)
	}
	for _, role := range []string{"CONTROL_PLANE", "WORKER"} {
		for _, what := range []string{"VCPUS", "MEMORY_MIB", "DISK_GIB"} {
			k := "ORBIVISOR_" + role + "_" + what
			if v := os.Getenv(k); v != "" {
				e.Sizes[k] = v
			}
		}
	}
	e.versions = readVersions(t, filepath.Join("..", "..", "versions.env"))
	e.KubernetesVersion = getenv("E2E_KUBERNETES_VERSION", strings.TrimPrefix(e.versions["KIND_NODE_IMAGE"], "kindest/node:"))
	e.dir = t.TempDir()
	return e
}

// readVersions reads k8s/versions.env (KEY=value lines).
func readVersions(t *testing.T, path string) map[string]string {
	t.Helper()
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	out := map[string]string{}
	s := bufio.NewScanner(f)
	for s.Scan() {
		line := strings.TrimSpace(s.Text())
		if k, v, ok := strings.Cut(line, "="); ok && !strings.HasPrefix(line, "#") {
			out[k] = v
		}
	}
	return out
}

// run runs a command and returns its standard output; a failure fails the test with its output.
func run(t *testing.T, ctx context.Context, extraEnv []string, stdin []byte, name string, args ...string) string {
	t.Helper()
	out, err := tryRun(ctx, extraEnv, stdin, name, args...)
	if err != nil {
		t.Fatalf("%s %s: %v", name, strings.Join(args, " "), err)
	}
	return out
}

func tryRun(ctx context.Context, extraEnv []string, stdin []byte, name string, args ...string) (string, error) {
	cmd := exec.CommandContext(ctx, name, args...)
	cmd.Env = append(os.Environ(), extraEnv...)
	if stdin != nil {
		cmd.Stdin = bytes.NewReader(stdin)
	}
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	if err := cmd.Run(); err != nil {
		return stdout.String(), fmt.Errorf("%w: %s", err, strings.TrimSpace(stderr.String()+"\n"+tail(stdout.String(), 2000)))
	}
	return stdout.String(), nil
}

func tail(s string, n int) string {
	if len(s) > n {
		return "…" + s[len(s)-n:]
	}
	return s
}

// kube is kubectl against one cluster.
type kube struct {
	t          *testing.T
	kubeconfig string
}

func (k kube) run(ctx context.Context, args ...string) string {
	k.t.Helper()
	return run(k.t, ctx, nil, nil, "kubectl", append([]string{"--kubeconfig", k.kubeconfig}, args...)...)
}

func (k kube) try(ctx context.Context, args ...string) (string, error) {
	return tryRun(ctx, nil, nil, "kubectl", append([]string{"--kubeconfig", k.kubeconfig}, args...)...)
}

func (k kube) apply(ctx context.Context, yaml string) {
	k.t.Helper()
	run(k.t, ctx, nil, []byte(yaml), "kubectl", "--kubeconfig", k.kubeconfig, "apply", "-f", "-")
}

// eventually calls f every interval until it reports done or the timeout passes (then fails with
// what f said last).
func eventually(t *testing.T, ctx context.Context, timeout, interval time.Duration, what string, f func() (bool, string)) {
	t.Helper()
	start := time.Now()
	deadline := start.Add(timeout)
	last := ""
	for {
		done, status := f()
		if done {
			t.Logf("%s: done in %s", what, time.Since(start).Round(time.Second))
			return
		}
		if status != last {
			t.Logf("%s: %s (%s)", what, status, time.Since(start).Round(time.Second))
			last = status
		}
		if time.Now().After(deadline) {
			t.Fatalf("%s: not done in %s: %s", what, timeout, status)
		}
		select {
		case <-ctx.Done():
			t.Fatalf("%s: %v", what, ctx.Err())
		case <-time.After(interval):
		}
	}
}

// splitYAML splits a multi-document YAML stream.
func splitYAML(s string) []string {
	var out []string
	for _, d := range strings.Split(s, "\n---\n") {
		if strings.TrimSpace(strings.TrimPrefix(d, "---\n")) != "" {
			out = append(out, strings.TrimPrefix(d, "---\n"))
		}
	}
	return out
}

// secretNamed is the document of the Secret with this metadata.name.
func secretNamed(t *testing.T, docs []string, name string) string {
	t.Helper()
	for _, d := range docs {
		if strings.Contains(d, "\n  name: "+name+"\n") {
			return d
		}
	}
	t.Fatalf("no Secret %s in `orbivisorctl k8s credentials create`'s output", name)
	return ""
}

// tokenOf is the token of a Secret document (config.yaml's `token: "…"` line).
func tokenOf(t *testing.T, doc string) string {
	t.Helper()
	for _, line := range strings.Split(doc, "\n") {
		if v, ok := strings.CutPrefix(strings.TrimSpace(line), "token: "); ok {
			return strings.Trim(v, `"`)
		}
	}
	t.Fatal("no token in the Secret")
	return ""
}
