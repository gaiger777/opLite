package controller

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/go-logr/logr"
	corev1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"
	ctrl "sigs.k8s.io/controller-runtime"
	"sigs.k8s.io/controller-runtime/pkg/client"
	"sigs.k8s.io/controller-runtime/pkg/envtest"
	"sigs.k8s.io/controller-runtime/pkg/log/zap"
	metricsserver "sigs.k8s.io/controller-runtime/pkg/metrics/server"
	"sigs.k8s.io/controller-runtime/pkg/webhook"

	"k8s.io/apimachinery/pkg/runtime"
	clientgoscheme "k8s.io/client-go/kubernetes/scheme"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
	"github.com/gaiger777/opLite/k8s/internal/orbtest"
)

// The reconcilers run in a manager against envtest (kube-apiserver + etcd, KUBEBUILDER_ASSETS — the
// Cluster API CRDs from the module, no Cluster API controllers: the tests play their part) with the
// webhooks, and against orbivisor-devserver (ORBIVISOR_DEVSERVER). Without both the tests skip.

var (
	kube    client.Client
	envErr  string
	nsCount atomic.Int64
)

func TestMain(m *testing.M) {
	code := func() int {
		if os.Getenv("KUBEBUILDER_ASSETS") == "" {
			envErr = "KUBEBUILDER_ASSETS is not set (setup-envtest use -p path)"
			return m.Run()
		}
		if orbtest.Binary() == "" {
			envErr = "ORBIVISOR_DEVSERVER is not set"
			return m.Run()
		}
		stop, err := startEnv()
		if err != nil {
			fmt.Fprintln(os.Stderr, "envtest:", err)
			return 1
		}
		defer stop()
		return m.Run()
	}()
	os.Exit(code)
}

func testScheme() *runtime.Scheme {
	s := runtime.NewScheme()
	for _, add := range []func(*runtime.Scheme) error{
		clientgoscheme.AddToScheme, clusterv1.AddToScheme, ipamv1.AddToScheme, infrav1.AddToScheme,
	} {
		if err := add(s); err != nil {
			panic(err)
		}
	}
	return s
}

// capiCRDs is the directory of the Cluster API CRDs in the module cache.
func capiCRDs() (string, error) {
	out, err := exec.Command("go", "list", "-m", "-f", "{{.Dir}}", "sigs.k8s.io/cluster-api").Output()
	if err != nil {
		return "", fmt.Errorf("go list sigs.k8s.io/cluster-api: %w", err)
	}
	return filepath.Join(strings.TrimSpace(string(out)), "core", "config", "crd", "bases"), nil
}

func startEnv() (func(), error) {
	capi, err := capiCRDs()
	if err != nil {
		return nil, err
	}
	env := &envtest.Environment{
		CRDInstallOptions: envtest.CRDInstallOptions{
			Paths: []string{
				filepath.Join("..", "..", "config", "crd", "bases"),
				filepath.Join(capi, "cluster.x-k8s.io_clusters.yaml"),
				filepath.Join(capi, "cluster.x-k8s.io_machines.yaml"),
				filepath.Join(capi, "ipam.cluster.x-k8s.io_ipaddressclaims.yaml"),
				filepath.Join(capi, "ipam.cluster.x-k8s.io_ipaddresses.yaml"),
			},
			ErrorIfPathMissing: true,
		},
		WebhookInstallOptions: envtest.WebhookInstallOptions{
			Paths: []string{filepath.Join("..", "..", "config", "webhook", "manifests.yaml")},
		},
	}
	cfg, err := env.Start()
	if err != nil {
		return nil, err
	}
	scheme := testScheme()
	if os.Getenv("CAPI_TEST_LOG") != "" {
		ctrl.SetLogger(zap.New(zap.UseDevMode(true)))
	} else {
		ctrl.SetLogger(logr.Discard())
	}
	wo := env.WebhookInstallOptions
	mgr, err := ctrl.NewManager(cfg, ctrl.Options{
		Scheme:  scheme,
		Metrics: metricsserver.Options{BindAddress: "0"},
		WebhookServer: webhook.NewServer(webhook.Options{
			Host: wo.LocalServingHost, Port: wo.LocalServingPort, CertDir: wo.LocalServingCertDir,
		}),
	})
	if err != nil {
		_ = env.Stop()
		return nil, err
	}
	// Short waits so a test sees a whole machine life in seconds.
	pollAfter, retryAfter = 200*time.Millisecond, time.Second
	ctx, cancel := context.WithCancel(ctrl.SetupSignalHandler())
	o := &Orbivisor{Version: "test", Poll: 50 * time.Millisecond}
	if err := (&ClusterReconciler{Client: mgr.GetClient(), Orbivisor: o}).SetupWithManager(ctx, mgr); err != nil {
		cancel()
		return nil, err
	}
	if err := (&MachineReconciler{Client: mgr.GetClient(), Orbivisor: o}).SetupWithManager(ctx, mgr); err != nil {
		cancel()
		return nil, err
	}
	if err := infrav1.SetupWebhooks(mgr); err != nil {
		cancel()
		return nil, err
	}
	done := make(chan error, 1)
	go func() { done <- mgr.Start(ctx) }()
	if !mgr.GetCache().WaitForCacheSync(ctx) {
		cancel()
		return nil, fmt.Errorf("cache did not sync")
	}
	kube, err = client.New(cfg, client.Options{Scheme: scheme})
	if err != nil {
		cancel()
		return nil, err
	}
	return func() {
		cancel()
		<-done
		_ = env.Stop()
	}, nil
}

func needEnv(t *testing.T) {
	t.Helper()
	if envErr != "" {
		t.Skip(envErr)
	}
}

// eventually polls cond until it returns "" or the time is up.
func eventually(t *testing.T, timeout time.Duration, cond func() string) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	last := ""
	for time.Now().Before(deadline) {
		if last = cond(); last == "" {
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	t.Fatalf("timed out: %s", last)
}

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

// fixture is one workload cluster: a devserver with an SDN network behind a router, a template VM,
// the cluster's credentials (CAPI token with the template, network and load balancer grants), a
// namespace with the credentials Secret, a Cluster and its OrbivisorCluster.
type fixture struct {
	s       *orbtest.Server
	creds   *orbtest.Credentials
	ns      string
	cluster *clusterv1.Cluster
	oc      *infrav1.OrbivisorCluster
	capi    *orbclient.Client
	// lbFolder is the id of the network folder testLBFolder
	lbFolder string
}

const (
	testNet      = "k8s-net"
	testBridge   = "k8s-bridge"
	testTemplate = "node-image"
	testZone     = "zone-a"
	testLBFolder = "k8s-lb"
)

func newFixture(t *testing.T, endpoint infrav1.EndpointSpec, devserverArgs ...string) *fixture {
	t.Helper()
	ctx := context.Background()
	s := orbtest.Start(t, devserverArgs...)
	a := s.Admin
	f := &fixture{s: s}
	f.creds = s.NewCredentials(t, "c1", "local")

	// The node's zone.
	var nd struct {
		Spec map[string]any `json:"spec"`
	}
	must(t, a.Get(ctx, "/nodes/"+s.Node, nil, &nd))
	must(t, a.Send(ctx, "PUT", "/nodes/"+s.Node, map[string]any{"spec": nd.Spec, "labels": map[string]string{"zone": testZone}}, nil))

	// An SDN network behind a router (the load balancer's VIP network) and the template.
	var network struct{ ID string }
	must(t, a.Send(ctx, "POST", "/networks", map[string]any{
		"name": testNet, "spec": map[string]any{"sdn": map[string]any{}, "subnets": []any{map[string]any{"cidr": "10.77.0.0/24"}}},
	}, &network))
	// A bridge network (static addresses from Cluster API IPAM; SDN addresses come from Orbivisor's IPAM).
	var bridge struct{ ID string }
	must(t, a.Send(ctx, "POST", "/networks", map[string]any{"name": testBridge, "spec": map[string]any{"bridge": "vmbr0"}}, &bridge))
	must(t, a.Send(ctx, "POST", "/routers", map[string]any{
		"name": "k8s-router", "spec": map[string]any{"interfaces": []any{map[string]any{"network": testNet}}},
	}, nil))
	_, err := a.CreateVolume(ctx, orbclient.CreateVolumeRequest{
		Name: "node-image-disk0", Spec: orbclient.VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"},
	}, func(*orbclient.Volume) string { return "" })
	must(t, err)
	var tmpl struct{ ID string }
	must(t, a.Send(ctx, "POST", "/vms", map[string]any{
		"name": testTemplate,
		"spec": map[string]any{
			"cpu": map[string]any{"cores": 1}, "memory_mib": 512, "machine": "virt",
			"disks": []any{map[string]any{"volume": "node-image-disk0", "bus": "virtio-blk"}},
			"nics":  []any{map[string]any{"network": testNet, "model": "virtio"}},
		},
	}, &tmpl))
	must(t, a.Send(ctx, "POST", "/vms/"+tmpl.ID+"/template", nil, nil))
	// The load balancers' network folder (`k8s credentials --lb-network`): the token may make load
	// balancers there only (plan 88-11 — the lab e2e found the endpoint's at the root refused).
	var lbFolder struct{ ID string }
	must(t, a.Send(ctx, "POST", "/folders", map[string]any{"name": testLBFolder, "kind": "network"}, &lbFolder))
	f.lbFolder = lbFolder.ID
	s.ExtendCAPI(t, f.creds,
		orbtest.Grant{Role: "k8s-clone", Privileges: []string{"vm.clone", "system.read"}, Target: orbtest.ObjectTarget("vm", tmpl.ID)},
		orbtest.Grant{Role: "k8s-assign", Privileges: []string{"network.assign", "system.read"}, Target: orbtest.ObjectTarget("network", network.ID)},
		orbtest.Grant{Role: "k8s-assign", Privileges: []string{"network.assign", "system.read"}, Target: orbtest.ObjectTarget("network", bridge.ID)},
		orbtest.Grant{Role: "k8s-lb", Privileges: []string{"network.config", "network.assign", "system.read"},
			Target: map[string]any{"type": "folder", "id": lbFolder.ID}},
		orbtest.Grant{Role: "k8s-cluster-read", Privileges: []string{"cluster.read", "system.read"}, Target: orbtest.RootTarget()},
	)
	f.capi, err = s.Client(f.creds.CAPI, "capi")
	must(t, err)

	f.ns = fmt.Sprintf("t%d", nsCount.Add(1))
	must(t, kube.Create(ctx, &corev1.Namespace{ObjectMeta: metav1.ObjectMeta{Name: f.ns}}))
	must(t, kube.Create(ctx, &corev1.Secret{
		ObjectMeta: metav1.ObjectMeta{Namespace: f.ns, Name: infrav1.DefaultCredentialsSecret},
		StringData: map[string]string{"config.yaml": fmt.Sprintf("url: %q\ntoken: %q\nca_fingerprint: %q\ncluster: %q\n",
			s.URL, f.creds.CAPI, s.CAFingerprint, f.creds.Cluster)},
	}))
	f.cluster = &clusterv1.Cluster{
		ObjectMeta: metav1.ObjectMeta{Namespace: f.ns, Name: "c1"},
		Spec: clusterv1.ClusterSpec{InfrastructureRef: clusterv1.ContractVersionedObjectReference{
			APIGroup: infrav1.GroupVersion.Group, Kind: "OrbivisorCluster", Name: "c1",
		}},
	}
	must(t, kube.Create(ctx, f.cluster))
	f.oc = &infrav1.OrbivisorCluster{
		ObjectMeta: metav1.ObjectMeta{
			Namespace: f.ns, Name: "c1",
			Labels:          map[string]string{clusterv1.ClusterNameLabel: "c1"},
			OwnerReferences: []metav1.OwnerReference{owner(f.cluster, "Cluster")},
		},
		Spec: infrav1.OrbivisorClusterSpec{Endpoint: endpoint},
	}
	must(t, kube.Create(ctx, f.oc))
	return f
}

func owner(o client.Object, kind string) metav1.OwnerReference {
	return metav1.OwnerReference{
		APIVersion: clusterv1.GroupVersion.String(), Kind: kind, Name: o.GetName(), UID: o.GetUID(),
	}
}

// provisioned waits for the OrbivisorCluster to be provisioned and marks the Cluster's infrastructure
// provisioned (the Cluster API cluster controller's part).
func (f *fixture) provisioned(t *testing.T) *infrav1.OrbivisorCluster {
	t.Helper()
	ctx := context.Background()
	oc := &infrav1.OrbivisorCluster{}
	eventually(t, 30*time.Second, func() string {
		if err := kube.Get(ctx, client.ObjectKeyFromObject(f.oc), oc); err != nil {
			return err.Error()
		}
		if !ptr.Deref(oc.Status.Initialization.Provisioned, false) {
			return fmt.Sprintf("not provisioned: %+v", oc.Status.Conditions)
		}
		return ""
	})
	c := &clusterv1.Cluster{}
	must(t, kube.Get(ctx, client.ObjectKeyFromObject(f.cluster), c))
	c.Status.Initialization.InfrastructureProvisioned = ptr.To(true)
	must(t, kube.Status().Update(ctx, c))
	return oc
}

// machine makes a Machine (control plane or worker, no bootstrap data yet) and its OrbivisorMachine.
func (f *fixture) machine(t *testing.T, name string, controlPlane bool, change ...func(*infrav1.OrbivisorMachine)) (*clusterv1.Machine, *infrav1.OrbivisorMachine) {
	t.Helper()
	ctx := context.Background()
	labels := map[string]string{clusterv1.ClusterNameLabel: f.cluster.Name}
	if controlPlane {
		labels[clusterv1.MachineControlPlaneLabel] = ""
	}
	m := &clusterv1.Machine{
		ObjectMeta: metav1.ObjectMeta{Namespace: f.ns, Name: name, Labels: labels},
		Spec: clusterv1.MachineSpec{
			ClusterName: f.cluster.Name,
			Bootstrap: clusterv1.Bootstrap{ConfigRef: clusterv1.ContractVersionedObjectReference{
				APIGroup: "bootstrap.cluster.x-k8s.io", Kind: "KubeadmConfig", Name: name,
			}},
			InfrastructureRef: clusterv1.ContractVersionedObjectReference{
				APIGroup: infrav1.GroupVersion.Group, Kind: "OrbivisorMachine", Name: name,
			},
			FailureDomain: testZone,
		},
	}
	must(t, kube.Create(ctx, m))
	om := &infrav1.OrbivisorMachine{
		ObjectMeta: metav1.ObjectMeta{
			Namespace: f.ns, Name: name, Labels: labels,
			OwnerReferences: []metav1.OwnerReference{owner(m, "Machine")},
		},
		Spec: infrav1.OrbivisorMachineSpec{
			// The devserver's storage cannot link (a lab pool can): full copies.
			Template: testTemplate, LinkedClone: ptr.To(false), VCPUs: 2, MemoryMiB: 1024, DiskSizeGiB: 2,
			Network: &infrav1.NetworkSpec{Devices: []infrav1.NetworkDevice{{Network: testNet}}},
		},
	}
	for _, c := range change {
		c(om)
	}
	must(t, kube.Create(ctx, om))
	return m, om
}

// bootstrap gives the Machine its bootstrap data (the bootstrap provider's part).
func (f *fixture) bootstrap(t *testing.T, m *clusterv1.Machine) {
	t.Helper()
	ctx := context.Background()
	must(t, kube.Create(ctx, &corev1.Secret{
		ObjectMeta: metav1.ObjectMeta{Namespace: f.ns, Name: m.Name + "-bootstrap"},
		Data: map[string][]byte{
			"value":  []byte("#cloud-config\nruncmd:\n- kubeadm join --token abcdef.0123456789abcdef\n"),
			"format": []byte("cloud-config"),
		},
	}))
	cur := &clusterv1.Machine{}
	must(t, kube.Get(ctx, client.ObjectKeyFromObject(m), cur))
	cur.Spec.Bootstrap.DataSecretName = ptr.To(m.Name + "-bootstrap")
	must(t, kube.Update(ctx, cur))
}

func condition(conds []metav1.Condition, t string) *metav1.Condition {
	for i := range conds {
		if conds[i].Type == t {
			return &conds[i]
		}
	}
	return nil
}

func (f *fixture) get(t *testing.T, om *infrav1.OrbivisorMachine) *infrav1.OrbivisorMachine {
	t.Helper()
	cur := &infrav1.OrbivisorMachine{}
	must(t, kube.Get(context.Background(), client.ObjectKeyFromObject(om), cur))
	return cur
}

// A cluster with a load balancer endpoint: the load balancer k8s-c1-apiserver with the cluster label
// and its VIP as the control plane endpoint, the zone failure domain, provisioned and Ready. A control
// plane machine does nothing before its bootstrap data, then is cloned (labels, cloud-init
// instance_id vm, SCSI controller, folder, the zone's node), powered on, gets its provider ID, its
// SDN address and the load balancer membership. Deleting it removes the member, deletes the VM and
// its clone disk and keeps a CSI volume (csi.orbivisor.io/pv) attached to it; deleting the cluster
// deletes the load balancer.
func TestClusterAndMachineLife(t *testing.T) {
	needEnv(t)
	ctx := context.Background()
	f := newFixture(t, infrav1.EndpointSpec{LoadBalancer: &infrav1.LoadBalancerEndpoint{Network: testNet, Folder: "/" + testLBFolder}})
	oc := f.provisioned(t)

	// Webhook defaults.
	if oc.Spec.CredentialsSecret() != infrav1.DefaultCredentialsSecret || oc.Spec.Endpoint.LoadBalancer.Port != 6443 ||
		oc.Spec.Placement == nil || !*oc.Spec.Placement.SpreadControlPlane {
		t.Fatalf("defaults: %+v", oc.Spec)
	}
	lb, err := api{f.capi}.loadBalancer(ctx, "k8s-c1-apiserver")
	must(t, err)
	if lb.Labels[naming.ClusterLabel] != "c1" || lb.Labels[naming.ManagedByLabel] != naming.ManagedByValue || lb.Spec.VIP == "" ||
		lb.Spec.Folder != f.lbFolder {
		t.Fatalf("load balancer %+v", lb)
	}
	if oc.Spec.ControlPlaneEndpoint.Host != lb.Spec.VIP || oc.Spec.ControlPlaneEndpoint.Port != 6443 {
		t.Fatalf("endpoint %+v, VIP %s", oc.Spec.ControlPlaneEndpoint, lb.Spec.VIP)
	}
	if len(oc.Status.FailureDomains) != 1 || oc.Status.FailureDomains[0].Name != testZone ||
		!ptr.Deref(oc.Status.FailureDomains[0].ControlPlane, false) {
		t.Fatalf("failure domains %+v", oc.Status.FailureDomains)
	}
	if c := condition(oc.Status.Conditions, infrav1.ReadyCondition); c == nil || c.Status != metav1.ConditionTrue {
		t.Fatalf("conditions %+v", oc.Status.Conditions)
	}
	if c := condition(oc.Status.Conditions, infrav1.LoadBalancerReadyCondition); c == nil || c.Status != metav1.ConditionTrue {
		t.Fatalf("conditions %+v", oc.Status.Conditions)
	}
	if oc.Status.FolderID != f.creds.Folder || oc.Status.Region == "" || oc.Status.ClusterLabel != "c1" {
		t.Fatalf("status %+v", oc.Status)
	}

	m, om := f.machine(t, "c1-cp-0", true)
	// Nothing before the bootstrap data.
	eventually(t, 10*time.Second, func() string {
		cur := f.get(t, om)
		if c := condition(cur.Status.Conditions, infrav1.VMProvisionedCondition); c == nil || c.Reason != infrav1.WaitingForBootstrapDataReason {
			return fmt.Sprintf("conditions %+v", cur.Status.Conditions)
		}
		if cur.Spec.LinkedClone == nil || cur.Spec.ScsiController == nil || !*cur.Spec.ScsiController {
			return fmt.Sprintf("defaults %+v", cur.Spec)
		}
		return ""
	})
	time.Sleep(time.Second)
	if _, err := f.s.Admin.VM(ctx, "c1-cp-0"); !orbclient.IsNotFound(err) {
		t.Fatalf("a VM before the bootstrap data: %v", err)
	}

	f.bootstrap(t, m)
	var cur *infrav1.OrbivisorMachine
	eventually(t, 60*time.Second, func() string {
		cur = f.get(t, om)
		if !ptr.Deref(cur.Status.Initialization.Provisioned, false) {
			return fmt.Sprintf("not provisioned: %+v", cur.Status.Conditions)
		}
		return ""
	})
	v, err := api{f.s.Admin}.vm(ctx, "c1-cp-0")
	must(t, err)
	if cur.Spec.ProviderID != "orbivisor://"+v.ID || cur.Status.VMID != v.ID || v.Status.Phase != phaseRunning {
		t.Fatalf("providerID %s status %+v, VM %s %s", cur.Spec.ProviderID, cur.Status, v.ID, v.Status.Phase)
	}
	want := map[string]string{
		naming.ClusterLabel: "c1", naming.RoleLabel: roleControlPlane, naming.MachineLabel: f.ns + "/c1-cp-0",
		naming.ManagedByLabel: naming.ManagedByValue,
	}
	for k, val := range want {
		if v.Labels[k] != val {
			t.Errorf("VM label %s = %q, want %q (%v)", k, v.Labels[k], val, v.Labels)
		}
	}
	if len(v.Spec.Nics) != 1 || len(v.Spec.Nics[0].IPs) != 1 {
		t.Fatalf("nics %+v", v.Spec.Nics)
	}
	if len(cur.Status.Addresses) != 2 || cur.Status.Addresses[0].Address != "c1-cp-0" ||
		cur.Status.Addresses[1].Type != clusterv1.MachineInternalIP || cur.Status.Addresses[1].Address != v.Spec.Nics[0].IPs[0] {
		t.Fatalf("addresses %+v", cur.Status.Addresses)
	}
	if cur.Status.FailureDomain != testZone || cur.Status.Node == "" || len(cur.Status.Volumes) != 1 {
		t.Fatalf("status %+v", cur.Status)
	}
	// The clone request's fields as the VM shows them.
	var raw struct {
		Spec struct {
			CPU            struct{ Cores int } `json:"cpu"`
			MemoryMiB      int                 `json:"memory_mib"`
			ScsiController bool                `json:"scsi_controller"`
			Folder         string              `json:"folder"`
			CloudInit      map[string]any      `json:"cloud_init"`
		} `json:"spec"`
	}
	must(t, f.s.Admin.Get(ctx, "/vms/"+v.ID, nil, &raw))
	if !raw.Spec.ScsiController || raw.Spec.Folder != f.creds.Folder || raw.Spec.MemoryMiB != 1024 ||
		raw.Spec.CloudInit["instance_id"] != "vm" || raw.Spec.CloudInit["hostname"] != "c1-cp-0" ||
		raw.Spec.CloudInit["user_data"] == nil || strings.Contains(fmt.Sprint(raw.Spec.CloudInit["user_data"]), "kubeadm") {
		t.Fatalf("VM spec %+v", raw.Spec)
	}
	disk, err := f.s.Admin.Volume(ctx, cur.Status.Volumes[0])
	must(t, err)
	if disk.Spec.SizeBytes != 2<<30 || disk.Labels[naming.ClusterLabel] != "c1" {
		t.Fatalf("root disk %+v", disk)
	}
	// The load balancer member.
	eventually(t, 10*time.Second, func() string {
		lb, err := api{f.capi}.loadBalancer(ctx, "k8s-c1-apiserver")
		if err != nil {
			return err.Error()
		}
		if len(lb.Spec.Listeners) != 1 || len(lb.Spec.Listeners[0].Members) != 1 || lb.Spec.Listeners[0].Members[0].VM != v.ID ||
			lb.Spec.Listeners[0].Members[0].Port != 6443 || lb.Spec.Listeners[0].Health == nil {
			return fmt.Sprintf("listeners %+v", lb.Spec.Listeners)
		}
		return ""
	})

	// A CSI volume attached to the machine's VM (the CSI token).
	csi, err := f.s.Client(f.creds.CSI, "csi")
	must(t, err)
	pv, err := csi.CreateVolume(ctx, orbclient.CreateVolumeRequest{
		Name: "pvc-1", Labels: map[string]string{naming.PVLabel: "pvc-1"},
		Spec: orbclient.VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"},
	}, func(*orbclient.Volume) string { return "" })
	must(t, err)
	_, err = csi.AttachDisk(ctx, v.ID, orbclient.AttachRequest{Volume: pv.ID, Bus: "scsi"})
	must(t, err)

	// Delete the machine.
	must(t, kube.Delete(ctx, om))
	eventually(t, 60*time.Second, func() string {
		got := &infrav1.OrbivisorMachine{}
		err := kube.Get(ctx, client.ObjectKeyFromObject(om), got)
		if err == nil {
			return fmt.Sprintf("still there: %+v", got.Status.Conditions)
		}
		return ""
	})
	if _, err := f.s.Admin.VM(ctx, v.ID); !orbclient.IsNotFound(err) {
		t.Fatalf("VM after delete: %v", err)
	}
	if _, err := f.s.Admin.Volume(ctx, disk.ID); !orbclient.IsNotFound(err) {
		t.Fatalf("root disk after delete: %v", err)
	}
	if left, err := f.s.Admin.Volume(ctx, pv.ID); err != nil || left.Labels[naming.PVLabel] != "pvc-1" {
		t.Fatalf("CSI volume after delete: %+v %v", left, err)
	}
	lb, err = api{f.capi}.loadBalancer(ctx, "k8s-c1-apiserver")
	must(t, err)
	if len(lb.Spec.Listeners[0].Members) != 0 {
		t.Fatalf("members after delete %+v", lb.Spec.Listeners[0].Members)
	}

	// Delete the cluster: the load balancer goes.
	must(t, kube.Delete(ctx, oc))
	eventually(t, 30*time.Second, func() string {
		if err := kube.Get(ctx, client.ObjectKeyFromObject(oc), &infrav1.OrbivisorCluster{}); err == nil {
			return "OrbivisorCluster still there"
		}
		return ""
	})
	if err := f.s.Admin.Get(ctx, "/load-balancers/k8s-c1-apiserver", nil, nil); !orbclient.IsNotFound(err) {
		t.Fatalf("load balancer after delete: %v", err)
	}
	// The folder of the credentials CLI (its grants point at it) stays.
	if oc.Status.FolderCreated {
		t.Fatal("the credentials folder counted as made by the provider")
	}
	if err := f.s.Admin.Get(ctx, "/folders/"+f.creds.Folder, nil, nil); err != nil {
		t.Fatalf("credentials folder after delete: %v", err)
	}
}

// A VM that already has the machine's name but belongs to another machine is not adopted: the
// condition is NameConflict and the VM stays as it is.
func TestMachineNameConflict(t *testing.T) {
	needEnv(t)
	ctx := context.Background()
	f := newFixture(t, infrav1.EndpointSpec{KubeVip: &infrav1.KubeVipEndpoint{Address: "192.0.2.10"}})
	oc := f.provisioned(t)
	if oc.Spec.ControlPlaneEndpoint.Host != "192.0.2.10" || oc.Spec.ControlPlaneEndpoint.Port != 6443 {
		t.Fatalf("kube-vip endpoint %+v", oc.Spec.ControlPlaneEndpoint)
	}
	// Someone else's VM of the name (in the cluster's fence and folder, another machine's).
	var other orbclient.VM
	must(t, f.s.Admin.Send(ctx, "POST", "/vms", map[string]any{
		"name":   "c1-md-0",
		"labels": map[string]string{naming.ClusterLabel: "c1", naming.MachineLabel: "other/c1-md-0"},
		"spec":   map[string]any{"cpu": map[string]any{"cores": 1}, "memory_mib": 256, "machine": "virt", "folder": f.creds.Folder},
	}, &other))
	m, om := f.machine(t, "c1-md-0", false)
	f.bootstrap(t, m)
	eventually(t, 30*time.Second, func() string {
		cur := f.get(t, om)
		c := condition(cur.Status.Conditions, infrav1.VMProvisionedCondition)
		if c == nil || c.Reason != infrav1.NameConflictReason || c.Status != metav1.ConditionFalse {
			return fmt.Sprintf("conditions %+v", cur.Status.Conditions)
		}
		return ""
	})
	v, err := f.s.Admin.VM(ctx, other.ID)
	must(t, err)
	if v.Labels[naming.MachineLabel] != "other/c1-md-0" || v.Status.Phase != phaseStopped {
		t.Fatalf("the other VM changed: %+v", v)
	}
	// Deleting the machine leaves the other VM alone.
	must(t, kube.Delete(ctx, om))
	eventually(t, 30*time.Second, func() string {
		if err := kube.Get(ctx, client.ObjectKeyFromObject(om), &infrav1.OrbivisorMachine{}); err == nil {
			return "still there"
		}
		return ""
	})
	if _, err := f.s.Admin.VM(ctx, other.ID); err != nil {
		t.Fatalf("the other VM: %v", err)
	}
}

// An Orbivisor cluster without a feature the provider needs (a rolling upgrade): the OrbivisorCluster
// is not provisioned and Ready says OrbivisorTooOld with the feature's name.
func TestOldServer(t *testing.T) {
	needEnv(t)
	ctx := context.Background()
	f := newFixture(t, infrav1.EndpointSpec{KubeVip: &infrav1.KubeVipEndpoint{Address: "192.0.2.10"}},
		"--without-feature", orbclient.FeatureVolumeSnapshots)
	eventually(t, 30*time.Second, func() string {
		oc := &infrav1.OrbivisorCluster{}
		if err := kube.Get(ctx, client.ObjectKeyFromObject(f.oc), oc); err != nil {
			return err.Error()
		}
		c := condition(oc.Status.Conditions, infrav1.ReadyCondition)
		if c == nil || c.Reason != infrav1.OrbivisorTooOldReason || !strings.Contains(c.Message, orbclient.FeatureVolumeSnapshots) {
			return fmt.Sprintf("conditions %+v", oc.Status.Conditions)
		}
		if oc.Status.Initialization.Provisioned != nil {
			return "provisioned"
		}
		return ""
	})
}

// A NIC with an ipPoolRef waits for its IPAddressClaim (made by the provider, owned by the machine) and
// gets the claimed address as a static cloud-init address; deleting the machine deletes the claim.
func TestIPAddressClaim(t *testing.T) {
	needEnv(t)
	ctx := context.Background()
	f := newFixture(t, infrav1.EndpointSpec{KubeVip: &infrav1.KubeVipEndpoint{Address: "192.0.2.10"}})
	f.provisioned(t)
	m, om := f.machine(t, "c1-md-1", false, func(om *infrav1.OrbivisorMachine) {
		om.Spec.Network.Devices[0] = infrav1.NetworkDevice{Network: testBridge, IPPoolRef: &ipamv1.IPPoolReference{
			APIGroup: "ipam.cluster.x-k8s.io", Kind: "InClusterIPPool", Name: "pool",
		}}
	})
	f.bootstrap(t, m)
	claim := &ipamv1.IPAddressClaim{}
	eventually(t, 10*time.Second, func() string {
		if err := kube.Get(ctx, client.ObjectKey{Namespace: f.ns, Name: "c1-md-1-0"}, claim); err != nil {
			return err.Error()
		}
		if c := condition(f.get(t, om).Status.Conditions, infrav1.VMProvisionedCondition); c == nil || c.Reason != infrav1.WaitingForIPAddressReason {
			return "not waiting for the address"
		}
		return ""
	})
	if claim.Spec.ClusterName != "c1" || claim.Spec.PoolRef.Name != "pool" || len(claim.OwnerReferences) != 1 {
		t.Fatalf("claim %+v", claim)
	}
	if _, err := f.s.Admin.VM(ctx, "c1-md-1"); !orbclient.IsNotFound(err) {
		t.Fatalf("a VM before the address: %v", err)
	}
	// The IPAM provider's part.
	must(t, kube.Create(ctx, &ipamv1.IPAddress{
		ObjectMeta: metav1.ObjectMeta{Namespace: f.ns, Name: "c1-md-1-0"},
		Spec: ipamv1.IPAddressSpec{
			ClaimRef: ipamv1.IPAddressClaimReference{Name: claim.Name},
			PoolRef:  claim.Spec.PoolRef,
			Address:  "10.77.0.50", Prefix: ptr.To[int32](24), Gateway: "10.77.0.1",
		},
	}))
	claim.Status.AddressRef = ipamv1.IPAddressReference{Name: "c1-md-1-0"}
	must(t, kube.Status().Update(ctx, claim))
	var cur *infrav1.OrbivisorMachine
	eventually(t, 30*time.Second, func() string {
		cur = f.get(t, om)
		if !ptr.Deref(cur.Status.Initialization.Provisioned, false) {
			return fmt.Sprintf("not provisioned: %+v", cur.Status.Conditions)
		}
		return ""
	})
	var raw struct {
		Spec struct {
			CloudInit struct {
				Networks []cloudInitNet `json:"networks"`
			} `json:"cloud_init"`
		} `json:"spec"`
	}
	must(t, f.s.Admin.Get(ctx, "/vms/c1-md-1", nil, &raw))
	if n := raw.Spec.CloudInit.Networks; len(n) != 1 || n[0].IPv4 == nil || n[0].IPv4.Address != "10.77.0.50/24" || n[0].IPv4.Gateway != "10.77.0.1" {
		t.Fatalf("cloud-init networks %+v", raw.Spec.CloudInit.Networks)
	}
	found := false
	for _, a := range cur.Status.Addresses {
		found = found || a.Address == "10.77.0.50"
	}
	if !found {
		t.Fatalf("addresses %+v", cur.Status.Addresses)
	}
	must(t, kube.Delete(ctx, om))
	eventually(t, 30*time.Second, func() string {
		if err := kube.Get(ctx, client.ObjectKeyFromObject(claim), &ipamv1.IPAddressClaim{}); err == nil {
			return "claim still there"
		}
		return ""
	})
}

// The validating webhook refuses a cluster without an endpoint and a machine whose spec changes.
func TestWebhooks(t *testing.T) {
	needEnv(t)
	ctx := context.Background()
	ns := fmt.Sprintf("t%d", nsCount.Add(1))
	must(t, kube.Create(ctx, &corev1.Namespace{ObjectMeta: metav1.ObjectMeta{Name: ns}}))
	bad := &infrav1.OrbivisorCluster{ObjectMeta: metav1.ObjectMeta{Namespace: ns, Name: "bad"}}
	if err := kube.Create(ctx, bad); err == nil || !strings.Contains(err.Error(), "spec.endpoint") {
		t.Fatalf("cluster without endpoint: %v", err)
	}
	om := &infrav1.OrbivisorMachine{
		ObjectMeta: metav1.ObjectMeta{Namespace: ns, Name: "m"},
		Spec:       infrav1.OrbivisorMachineSpec{Template: "node-image"},
	}
	must(t, kube.Create(ctx, om))
	om.Spec.VCPUs = 4
	if err := kube.Update(ctx, om); err == nil || !strings.Contains(err.Error(), "immutable") {
		t.Fatalf("machine change: %v", err)
	}
	cur := &infrav1.OrbivisorMachine{}
	must(t, kube.Get(ctx, client.ObjectKeyFromObject(om), cur))
	cur.Spec.ProviderID = "orbivisor://0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"
	must(t, kube.Update(ctx, cur))
}
