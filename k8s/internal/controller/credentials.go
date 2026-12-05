// Package controller is the Orbivisor Cluster API infrastructure provider (design §10): the
// OrbivisorCluster reconciler (credentials, version check, folder, endpoint load balancer, failure
// domains) and the OrbivisorMachine reconciler (bootstrap data, clone, placement, power, provider ID,
// addresses, load balancer members, deletion).
package controller

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"sync"
	"time"

	"go.yaml.in/yaml/v3"
	corev1 "k8s.io/api/core/v1"
	apierrors "k8s.io/apimachinery/pkg/api/errors"
	"k8s.io/apimachinery/pkg/types"
	"sigs.k8s.io/controller-runtime/pkg/client"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Features is what the provider needs from the Orbivisor cluster (design §10.2).
var Features = []string{
	orbclient.FeatureK8sIntegration,
	orbclient.FeatureDiskAttach,
	orbclient.FeatureVolumeSnapshots,
}

// credentials is the config.yaml of the orbivisor-capi-credentials Secret (`orbivisorctl k8s
// credentials`: url, token, ca_fingerprint, cluster, region).
type credentials struct {
	URL           string `yaml:"url"`
	Token         string `yaml:"token"`
	CAFingerprint string `yaml:"ca_fingerprint"`
	CAPEM         string `yaml:"ca_pem"`
	// Cluster is the Kubernetes cluster name of the credentials — the fence label value of the token.
	Cluster string `yaml:"cluster"`
	Region  string `yaml:"region"`
}

// errCredentials is a missing or bad Secret (condition CredentialsError).
type errCredentials struct{ msg string }

func (e *errCredentials) Error() string { return e.msg }

// Orbivisor holds what the reconcilers share: the API clients per credentials Secret and the lock of
// each cluster's endpoint load balancer members.
type Orbivisor struct {
	// Version goes into the Orbivisor-Client header (orbivisor-capi/<version>).
	Version string
	// Poll is the Task and VM polling interval.
	Poll time.Duration

	mu      sync.Mutex
	clients map[string]cachedClient
	locks   map[string]*sync.Mutex
	clones  map[types.UID]cloneState
}

// cloneState is a machine's last clone Task (and when it was seen failed).
type cloneState struct {
	task   string
	failed time.Time
}

func (o *Orbivisor) cloneTask(uid types.UID) cloneState {
	o.mu.Lock()
	defer o.mu.Unlock()
	return o.clones[uid]
}

func (o *Orbivisor) startedClone(uid types.UID, task string) {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.clones == nil {
		o.clones = map[types.UID]cloneState{}
	}
	o.clones[uid] = cloneState{task: task}
}

// cloneFailed notes that task failed and returns how long to wait before cloning again.
func (o *Orbivisor) cloneFailed(uid types.UID, task string) time.Duration {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.clones == nil {
		o.clones = map[types.UID]cloneState{}
	}
	c := o.clones[uid]
	if c.task != task || c.failed.IsZero() {
		c = cloneState{task: task, failed: time.Now()}
		o.clones[uid] = c
	}
	return time.Until(c.failed.Add(retryAfter))
}

func (o *Orbivisor) forgetClone(uid types.UID) {
	o.mu.Lock()
	defer o.mu.Unlock()
	delete(o.clones, uid)
}

type cachedClient struct {
	version string
	session *session
}

// session is one Orbivisor cluster seen through one cluster's credentials.
type session struct {
	api
	// cluster is the fence label value (k8s.orbivisor.io/cluster) of every object of the cluster.
	cluster string
	region  string
}

// session reads the credentials Secret of an OrbivisorCluster and returns its API client (cached by the
// Secret's resourceVersion). defaultCluster is the cluster label when the Secret has no `cluster`.
func (o *Orbivisor) session(ctx context.Context, kube client.Reader, oc *infrav1.OrbivisorCluster, defaultCluster string) (*session, error) {
	var secret corev1.Secret
	key := client.ObjectKey{Namespace: oc.Namespace, Name: oc.Spec.CredentialsSecret()}
	if err := kube.Get(ctx, key, &secret); err != nil {
		if apierrors.IsNotFound(err) {
			return nil, &errCredentials{fmt.Sprintf("secret %s not found (orbivisorctl k8s credentials create)", key)}
		}
		return nil, err
	}
	o.mu.Lock()
	defer o.mu.Unlock()
	if c, ok := o.clients[key.String()]; ok && c.version == secret.ResourceVersion {
		return c.session, nil
	}
	raw, ok := secret.Data["config.yaml"]
	if !ok {
		return nil, &errCredentials{fmt.Sprintf("secret %s has no config.yaml", key)}
	}
	var cred credentials
	if err := yaml.Unmarshal(raw, &cred); err != nil {
		return nil, &errCredentials{fmt.Sprintf("secret %s: config.yaml: %v", key, err)}
	}
	var missing []string
	if strings.TrimSpace(cred.URL) == "" {
		missing = append(missing, "url")
	}
	if strings.TrimSpace(cred.Token) == "" {
		missing = append(missing, "token")
	}
	if len(missing) > 0 {
		return nil, &errCredentials{fmt.Sprintf("secret %s: config.yaml has no %s", key, strings.Join(missing, ", "))}
	}
	c, err := orbclient.New(orbclient.Config{
		URL: cred.URL, Token: cred.Token, CAFingerprint: cred.CAFingerprint, CAPEM: cred.CAPEM,
		Component: "capi", Version: o.Version,
	})
	if err != nil {
		var te *orbclient.TransportError
		if errors.As(err, &te) {
			return nil, err
		}
		return nil, &errCredentials{fmt.Sprintf("secret %s: %v", key, err)}
	}
	if o.Poll > 0 {
		c.Poll = o.Poll
	}
	s := &session{api: api{c}, cluster: cred.Cluster, region: cred.Region}
	if s.cluster == "" {
		s.cluster = defaultCluster
	}
	if o.clients == nil {
		o.clients = map[string]cachedClient{}
	}
	o.clients[key.String()] = cachedClient{version: secret.ResourceVersion, session: s}
	return s, nil
}

// lock is the lock of one cluster's endpoint load balancer members.
func (o *Orbivisor) lock(cluster string) *sync.Mutex {
	o.mu.Lock()
	defer o.mu.Unlock()
	if o.locks == nil {
		o.locks = map[string]*sync.Mutex{}
	}
	l, ok := o.locks[cluster]
	if !ok {
		l = &sync.Mutex{}
		o.locks[cluster] = l
	}
	return l
}
