package ccm

import (
	"context"
	"fmt"
	"io"
	"time"

	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/labels"
	"k8s.io/client-go/informers"
	"k8s.io/client-go/kubernetes"
	corelisters "k8s.io/client-go/listers/core/v1"
	cloudprovider "k8s.io/cloud-provider"
	"k8s.io/klog/v2"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// ProviderName is the cloud provider name (--cloud-provider=orbivisor).
const ProviderName = "orbivisor"

// HostSyncPeriod is how often the node label node.orbivisor.io/host follows VM moves (the cloud node
// controller sets the labels of InstanceMetadata only when a node joins).
const HostSyncPeriod = 5 * time.Minute

// Cloud is the Orbivisor cloud provider (cloudprovider.Interface, InformerUser).
type Cloud struct {
	cfg      Config
	client   *orbclient.Client
	region   string
	lbFolder string
	guests   *guestCache
	lb       *loadBalancers

	kube       kubernetes.Interface
	stop       <-chan struct{}
	nodeLister corelisters.NodeLister
}

var (
	_ cloudprovider.Interface    = (*Cloud)(nil)
	_ cloudprovider.InformerUser = (*Cloud)(nil)
	_ cloudprovider.InstancesV2  = (*Cloud)(nil)
)

// New connects to Orbivisor: it needs the k8s-integration feature (fenced tokens, label lists),
// reads the region (the Orbivisor cluster name) when the config has none and finds the load
// balancer folder.
func New(ctx context.Context, cfg Config, version string) (*Cloud, error) {
	client, err := orbclient.New(orbclient.Config{
		URL: cfg.URL, Token: cfg.Token, CAFingerprint: cfg.CAFingerprint, CAPEM: cfg.CAPEM,
		Component: "ccm", Version: version,
	})
	if err != nil {
		return nil, err
	}
	return newCloud(ctx, cfg, client)
}

func newCloud(ctx context.Context, cfg Config, client *orbclient.Client) (*Cloud, error) {
	f, err := client.RequireFeatures(ctx, orbclient.FeatureK8sIntegration)
	if err != nil {
		return nil, err
	}
	c := &Cloud{cfg: cfg, client: client, region: cfg.Region}
	if c.region == "" {
		c.region = f.Name
	}
	if cfg.LBFolder != "" {
		if c.lbFolder, err = client.FolderByPath(ctx, cfg.LBFolder); err != nil {
			return nil, fmt.Errorf("lbFolder: %w", err)
		}
	}
	c.guests = newGuestCache(client.Guest)
	c.lb = newLoadBalancers(c)
	return c, nil
}

// Region is the topology region of every node.
func (c *Cloud) Region() string { return c.region }

// Initialize keeps the Kubernetes client (the host label sync and the Local policy watch use it).
func (c *Cloud) Initialize(clientBuilder cloudprovider.ControllerClientBuilder, stop <-chan struct{}) {
	c.kube = clientBuilder.ClientOrDie("orbivisor-ccm")
	c.stop = stop
}

// SetInformers starts what the stock controllers do not do: the node label node.orbivisor.io/host
// follows VM moves, and the members of `externalTrafficPolicy: Local` load balancers follow the
// Service's endpoints.
func (c *Cloud) SetInformers(f informers.SharedInformerFactory) {
	c.nodeLister = f.Core().V1().Nodes().Lister()
	c.lb.watch(f, c.stop)
	go c.syncHostsLoop()
}

// LoadBalancer is on when lbNetwork is set.
func (c *Cloud) LoadBalancer() (cloudprovider.LoadBalancer, bool) {
	return c.lb, c.cfg.LBNetwork != ""
}

// Instances is the old interface (InstancesV2 replaces it).
func (c *Cloud) Instances() (cloudprovider.Instances, bool) { return nil, false }

// InstancesV2 ties nodes to VMs.
func (c *Cloud) InstancesV2() (cloudprovider.InstancesV2, bool) { return c, true }

// Zones is not used with InstancesV2.
func (c *Cloud) Zones() (cloudprovider.Zones, bool) { return nil, false }

// Clusters is not supported.
func (c *Cloud) Clusters() (cloudprovider.Clusters, bool) { return nil, false }

// Routes is not supported (the CNI routes pods).
func (c *Cloud) Routes() (cloudprovider.Routes, bool) { return nil, false }

// ProviderName is orbivisor.
func (c *Cloud) ProviderName() string { return ProviderName }

// HasClusterID: the cluster name labels every VM and load balancer.
func (c *Cloud) HasClusterID() bool { return c.cfg.Cluster != "" }

// syncHostsLoop corrects node.orbivisor.io/host every HostSyncPeriod.
func (c *Cloud) syncHostsLoop() {
	t := time.NewTicker(HostSyncPeriod)
	defer t.Stop()
	for {
		select {
		case <-c.stop:
			return
		case <-t.C:
		}
		ctx, cancel := context.WithTimeout(context.Background(), HostSyncPeriod)
		if err := c.syncHosts(ctx); err != nil {
			klog.Warningf("orbivisor: node host labels: %v", err)
		}
		cancel()
	}
}

// syncHosts sets node.orbivisor.io/host on every node whose VM moved.
func (c *Cloud) syncHosts(ctx context.Context) error {
	nodes, err := c.nodeLister.List(labels.Everything())
	if err != nil {
		return err
	}
	hosts, err := c.hostNames(ctx)
	if err != nil {
		return err
	}
	vms, err := c.client.Instances(ctx, naming.ClusterSelector(c.cfg.Cluster))
	if err != nil {
		return err
	}
	byID := map[string]*orbclient.Instance{}
	for i := range vms {
		byID[vms[i].ID] = &vms[i]
	}
	for _, n := range nodes {
		id, err := naming.ParseProviderID(n.Spec.ProviderID)
		if err != nil || byID[id] == nil || byID[id].Status.Node == nil {
			continue
		}
		host := hosts[*byID[id].Status.Node].Name
		if host == "" || n.Labels[naming.HostLabel] == host {
			continue
		}
		patch := fmt.Sprintf(`{"metadata":{"labels":{%q:%q}}}`, naming.HostLabel, host)
		if _, err := c.kube.CoreV1().Nodes().Patch(ctx, n.Name, "application/strategic-merge-patch+json",
			[]byte(patch), metav1.PatchOptions{FieldManager: "orbivisor-ccm"}); err != nil {
			klog.Warningf("orbivisor: node %s: label %s=%s: %v", n.Name, naming.HostLabel, host, err)
		}
	}
	return nil
}

// hostNames maps Orbivisor node ids to the nodes.
func (c *Cloud) hostNames(ctx context.Context) (map[string]orbclient.Node, error) {
	nodes, err := c.client.Nodes(ctx)
	if err != nil {
		return nil, fmt.Errorf("reading the Orbivisor nodes (the token needs cluster.read): %w", err)
	}
	out := map[string]orbclient.Node{}
	for _, n := range nodes {
		out[n.ID] = n
	}
	return out, nil
}

// Register adds the provider to the cloud provider registry (--cloud-provider=orbivisor); the
// settings path is read after the cloud config.
func Register(version, settings string) {
	cloudprovider.RegisterCloudProvider(ProviderName, func(r io.Reader) (cloudprovider.Interface, error) {
		if r == nil {
			return nil, fmt.Errorf("--cloud-config is required (the orbivisor-ccm Secret's config.yaml)")
		}
		cfg, err := readConfig(r, settings)
		if err != nil {
			return nil, err
		}
		ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
		defer cancel()
		return New(ctx, *cfg, version)
	})
}
