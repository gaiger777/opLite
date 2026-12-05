package ccm

import (
	"context"
	"strconv"
	"strings"
	"testing"
	"time"

	v1 "k8s.io/api/core/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"
	"k8s.io/client-go/kubernetes/fake"
	corelisters "k8s.io/client-go/listers/core/v1"
	"k8s.io/client-go/tools/cache"
	cloudprovider "k8s.io/cloud-provider"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
	"github.com/gaiger777/opLite/k8s/internal/orbtest"
)

// env is a devserver with SDN "set up" (nothing reaches OVN): the overlay network k8s behind router
// r1 whose outside is the provider network public, a network folder k8s-lb for the load balancers,
// cluster c1's credentials and a CCM on its fenced token.
type env struct {
	s     *orbtest.Server
	creds *orbtest.Credentials
	cloud *Cloud
	ctx   context.Context
}

func setup(t *testing.T) *env {
	t.Helper()
	s := orbtest.Start(t)
	ctx := context.Background()
	a := s.Admin
	must := func(err error) {
		t.Helper()
		if err != nil {
			t.Fatal(err)
		}
	}
	must(a.Send(ctx, "POST", "/networks", map[string]any{"name": "public", "spec": map[string]any{
		"sdn": map[string]any{"provider": map[string]any{"physnet": "phys0"}},
		"subnets": []any{map[string]any{"cidr": "192.0.2.0/24", "gateway": "192.0.2.1",
			"floating_pools": []any{map[string]any{"start": "192.0.2.100", "end": "192.0.2.150"}}}},
	}}, nil))
	must(a.Send(ctx, "POST", "/networks", map[string]any{"name": "k8s", "spec": map[string]any{
		"sdn": map[string]any{}, "subnets": []any{map[string]any{"cidr": "10.77.0.0/24"}},
	}}, nil))
	must(a.Send(ctx, "POST", "/routers", map[string]any{"name": "r1", "spec": map[string]any{
		"external": map[string]any{"network": "public"}, "interfaces": []any{map[string]any{"network": "k8s"}},
	}}, nil))
	var folder struct{ ID string }
	must(a.Send(ctx, "POST", "/folders", map[string]any{"name": "k8s-lb", "kind": "network"}, &folder))
	creds := s.NewCredentials(t, "c1", "local")
	token := s.NewCCMToken(t, creds, folder.ID, "k8s", "public")
	client, err := s.Client(token, "ccm")
	must(err)
	cloud, err := newCloud(ctx, Config{Cluster: "c1", LBNetwork: "k8s", LBFolder: "/k8s-lb", ExternalNetwork: "public"}, client)
	must(err)
	if cloud.lbFolder != folder.ID {
		t.Fatalf("lbFolder %s, want %s", cloud.lbFolder, folder.ID)
	}
	return &env{s: s, creds: creds, cloud: cloud, ctx: ctx}
}

// vm makes a VM (2 vCPU, 2 GiB) labelled for cluster ("" = no label) in c1's folder (another
// cluster's VMs go to the root). A stopped VM has a NIC on k8s; a running one has no NIC — the
// devserver node is not an OVN chassis, so a VM on an SDN network cannot start there.
func (e *env) vm(t *testing.T, name, cluster string, running bool) *orbclient.Instance {
	t.Helper()
	spec := map[string]any{"cpu": map[string]any{"cores": 2}, "memory_mib": 2048, "machine": "virt"}
	if !running {
		spec["nics"] = []any{map[string]any{"network": "k8s", "model": "virtio"}}
	}
	body := map[string]any{"name": name, "spec": spec}
	if cluster == "c1" {
		spec["folder"] = e.creds.Folder
	}
	if cluster != "" {
		body["labels"] = naming.ClusterSelector(cluster)
	}
	var vm orbclient.Instance
	if err := e.s.Admin.Send(e.ctx, "POST", "/vms", body, &vm); err != nil {
		t.Fatal(err)
	}
	if running {
		e.power(t, vm.ID, "start", orbclient.PhaseRunning)
	}
	got, err := e.s.Admin.Instance(e.ctx, vm.ID)
	if err != nil {
		t.Fatal(err)
	}
	return got
}

func (e *env) power(t *testing.T, id, action, phase string) {
	t.Helper()
	var task orbclient.Task
	if err := e.s.Admin.Send(e.ctx, "POST", "/vms/"+id+"/actions/"+action, nil, &task); err != nil {
		t.Fatal(err)
	}
	if task.ID != "" {
		if _, err := e.s.Admin.WaitTask(e.ctx, task.ID); err != nil {
			t.Fatal(err)
		}
	}
	for deadline := time.Now().Add(30 * time.Second); ; time.Sleep(50 * time.Millisecond) {
		v, err := e.s.Admin.Instance(e.ctx, id)
		if err != nil {
			t.Fatal(err)
		}
		if v.Status.Phase == phase {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("VM %s: %s, want %s", id, v.Status.Phase, phase)
		}
	}
}

func knode(name string, vm *orbclient.Instance) *v1.Node {
	n := &v1.Node{ObjectMeta: metav1.ObjectMeta{Name: name}}
	if vm != nil {
		n.Spec.ProviderID = naming.ProviderID(vm.ID)
	}
	return n
}

// InstancesV2 against the devserver: a stopped VM's metadata (provider ID, instance type, SDN
// address, floating IP; no zone while it runs nowhere) and shutdown, by providerID and by name; a
// running VM's zone and host (the node), region (the Orbivisor cluster); a deleted VM does not exist;
// another cluster's VM and an unlabelled one are ignored (the token reads every VM).
func TestInstancesV2Devserver(t *testing.T) {
	e := setup(t)
	c := e.cloud
	w1 := e.vm(t, "w1", "c1", false)
	if len(w1.Spec.NICs) != 1 || len(w1.Spec.NICs[0].IPs) != 1 {
		t.Fatalf("w1 NICs %+v", w1.Spec.NICs)
	}
	ip := w1.Spec.NICs[0].IPs[0]
	var fip orbclient.FloatingIP
	if err := e.s.Admin.Send(e.ctx, "POST", "/floating-ips", map[string]any{"name": "w1", "spec": map[string]any{
		"network": "public", "target": map[string]any{"vm": w1.ID, "mac": w1.Spec.NICs[0].MAC},
	}}, &fip); err != nil {
		t.Fatal(err)
	}
	for _, n := range []*v1.Node{knode("w1", w1), knode("w1", nil)} {
		ok, err := c.InstanceExists(e.ctx, n)
		if err != nil || !ok {
			t.Fatalf("exists %q: %v %v", n.Spec.ProviderID, ok, err)
		}
		down, err := c.InstanceShutdown(e.ctx, n)
		if err != nil || !down {
			t.Errorf("stopped VM: shutdown %v %v", down, err)
		}
		md, err := c.InstanceMetadata(e.ctx, n)
		if err != nil {
			t.Fatal(err)
		}
		want := "InternalIP=" + ip + " ExternalIP=" + fip.Spec.Address + " Hostname=w1"
		if md.ProviderID != naming.ProviderID(w1.ID) || md.InstanceType != "c2m2" || addrs(md.NodeAddresses) != want ||
			md.Zone != "" || md.Region != "devserver" || md.AdditionalLabels != nil {
			t.Errorf("metadata %+v (addresses %s, want %s)", md, addrs(md.NodeAddresses), want)
		}
	}

	r1 := e.vm(t, "r1", "c1", true)
	down, err := c.InstanceShutdown(e.ctx, knode("r1", r1))
	if err != nil || down {
		t.Errorf("running VM: shutdown %v %v", down, err)
	}
	md, err := c.InstanceMetadata(e.ctx, knode("r1", r1))
	if err != nil || md.Zone != "dev1" || md.AdditionalLabels[naming.HostLabel] != "dev1" ||
		addrs(md.NodeAddresses) != "Hostname=r1" {
		t.Errorf("running VM metadata %+v %v", md, err)
	}
	// The periodic sync corrects a node's host label after a move (and leaves other nodes alone).
	moved := knode("r1", r1)
	moved.Labels = map[string]string{naming.HostLabel: "old-node"}
	idle := knode("w1", w1)
	idle.Labels = map[string]string{naming.HostLabel: "old-node"}
	c.kube = fake.NewClientset(moved, idle)
	idx := cache.NewIndexer(cache.MetaNamespaceKeyFunc, cache.Indexers{})
	for _, n := range []*v1.Node{moved, idle} {
		if err := idx.Add(n); err != nil {
			t.Fatal(err)
		}
	}
	c.nodeLister = corelisters.NewNodeLister(idx)
	if err := c.syncHosts(e.ctx); err != nil {
		t.Fatal(err)
	}
	for name, want := range map[string]string{"r1": "dev1", "w1": "old-node"} {
		n, err := c.kube.CoreV1().Nodes().Get(e.ctx, name, metav1.GetOptions{})
		if err != nil || n.Labels[naming.HostLabel] != want {
			t.Errorf("node %s host label %v %v, want %s", name, n.Labels, err, want)
		}
	}

	gone := e.vm(t, "w3", "c1", false)
	if err := e.s.Admin.Send(e.ctx, "DELETE", "/vms/"+gone.ID, nil, nil); err != nil {
		t.Fatal(err)
	}
	for deadline := time.Now().Add(30 * time.Second); ; time.Sleep(50 * time.Millisecond) {
		if _, err := e.s.Admin.Instance(e.ctx, gone.ID); orbclient.IsNotFound(err) {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("w3 was not deleted")
		}
	}
	for _, n := range []*v1.Node{knode("w3", gone), knode("w3", nil)} {
		ok, err := c.InstanceExists(e.ctx, n)
		if err != nil || ok {
			t.Errorf("deleted VM %q exists: %v %v", n.Spec.ProviderID, ok, err)
		}
		if _, err := c.InstanceMetadata(e.ctx, n); err != cloudprovider.InstanceNotFound {
			t.Errorf("deleted VM metadata: %v", err)
		}
	}

	for _, cluster := range []string{"c2", ""} {
		other := e.vm(t, "x"+cluster+"x", cluster, false)
		for _, n := range []*v1.Node{knode(other.Name, other), knode(other.Name, nil)} {
			ok, err := c.InstanceExists(e.ctx, n)
			if err != nil || ok {
				t.Errorf("VM of cluster %q counts: %v %v", cluster, ok, err)
			}
		}
	}
	if _, err := c.InstanceExists(e.ctx, &v1.Node{Spec: v1.NodeSpec{ProviderID: "aws:///i-1"}}); err == nil {
		t.Error("another provider's ID")
	}
}

func svc(name, uid string, ports ...v1.ServicePort) *v1.Service {
	return &v1.Service{
		ObjectMeta: metav1.ObjectMeta{Namespace: "web", Name: name, UID: types.UID(uid)},
		Spec:       v1.ServiceSpec{Type: v1.ServiceTypeLoadBalancer, Ports: ports},
	}
}

func (e *env) lb(t *testing.T, name string) *orbclient.LoadBalancer {
	t.Helper()
	lb, err := e.s.Admin.LoadBalancerByName(e.ctx, name)
	if err != nil {
		t.Fatal(err)
	}
	return lb
}

// LoadBalancer against the devserver: create (labels, folder, external VIP, members = this cluster's
// node VMs by their k8s NIC on the nodePort), update with more nodes and a changed port, Local policy,
// someone else's load balancer of the same name is never taken over or deleted, delete only with the
// Service's UID.
func TestLoadBalancerDevserver(t *testing.T) {
	e := setup(t)
	lbs, ok := e.cloud.LoadBalancer()
	if !ok {
		t.Fatal("load balancer off")
	}
	w1, w2, w3 := e.vm(t, "w1", "c1", false), e.vm(t, "w2", "c1", false), e.vm(t, "w3", "c1", false)
	intruder := e.vm(t, "intruder", "c2", false)
	nodes := []*v1.Node{knode("w1", w1), knode("w2", w2), knode("intruder", intruder)}
	s := svc("nginx", "uid-1", tcp(80, 30080))

	st, err := lbs.EnsureLoadBalancer(e.ctx, "kubernetes", s, nodes)
	if err != nil {
		t.Fatal(err)
	}
	lb := e.lb(t, "k8s-c1-web-nginx")
	if lb.Labels[naming.ClusterLabel] != "c1" || lb.Labels[naming.ServiceUIDLabel] != "uid-1" ||
		lb.Labels[naming.ServiceLabel] != "web/nginx" || lb.Labels[naming.ManagedByLabel] != "kubernetes" {
		t.Errorf("labels %v", lb.Labels)
	}
	if lb.Spec.Folder != e.cloud.lbFolder || lb.Spec.Network != "k8s" || lb.Spec.External == nil ||
		lb.Spec.External.Network != "public" || lb.Spec.External.IP == "" || lb.Spec.VIP == "" {
		t.Errorf("spec %+v", lb.Spec)
	}
	if len(st.Ingress) != 2 || st.Ingress[0].IP != lb.Spec.External.IP || st.Ingress[1].IP != lb.Spec.VIP {
		t.Errorf("status %+v", st)
	}
	members := func(lb *orbclient.LoadBalancer) string {
		var out []string
		for _, l := range lb.Spec.Listeners {
			var m []string
			for _, x := range l.Members {
				for name, vm := range map[string]*orbclient.Instance{"w1": w1, "w2": w2, "w3": w3, "intruder": intruder} {
					if x.VM == vm.ID && x.MAC == vm.Spec.NICs[0].MAC {
						m = append(m, name)
					}
				}
				if x.Port != l.Members[0].Port {
					m = append(m, "port?")
				}
			}
			port := 0
			if len(l.Members) > 0 {
				port = l.Members[0].Port
			}
			out = append(out, l.Protocol+"/"+strconv.Itoa(l.Port)+"→"+strconv.Itoa(port)+":"+strings.Join(m, ","))
		}
		return strings.Join(out, " ")
	}
	if got := members(lb); got != "tcp/80→30080:w1,w2" {
		t.Errorf("members %s", got)
	}
	if lb.Spec.Listeners[0].Health == nil || lb.Spec.Listeners[0].Health.IntervalSecs != 5 {
		t.Errorf("health %+v", lb.Spec.Listeners[0].Health)
	}
	// Ensure again changes nothing (no write).
	if _, err := lbs.EnsureLoadBalancer(e.ctx, "kubernetes", s, nodes); err != nil {
		t.Fatal(err)
	}
	if again := e.lb(t, lb.Name); again.Revision != lb.Revision {
		t.Errorf("unchanged Service rewrote the load balancer: %d → %d", lb.Revision, again.Revision)
	}

	// More nodes and a changed port: patched in place (same VIPs).
	s.Spec.Ports = []v1.ServicePort{tcp(8080, 30081), {Protocol: v1.ProtocolUDP, Port: 53, NodePort: 30053}}
	if err := lbs.UpdateLoadBalancer(e.ctx, "kubernetes", s, append(nodes, knode("w3", w3))); err != nil {
		t.Fatal(err)
	}
	up := e.lb(t, lb.Name)
	if got := members(up); got != "tcp/8080→30081:w1,w2,w3 udp/53→30053:w1,w2,w3" {
		t.Errorf("updated members %s", got)
	}
	if up.ID != lb.ID || up.Spec.VIP != lb.Spec.VIP || up.Spec.External.IP != lb.Spec.External.IP {
		t.Errorf("update replaced the load balancer: %+v", up.Spec)
	}
	if _, exists, err := lbs.GetLoadBalancer(e.ctx, "kubernetes", s); err != nil || !exists {
		t.Errorf("get: %v %v", exists, err)
	}

	// externalTrafficPolicy: Local — only the endpoint nodes.
	lbs.(*loadBalancers).endpointNodes = func(*v1.Service) (map[string]bool, error) {
		return map[string]bool{"w2": true}, nil
	}
	s.Spec.ExternalTrafficPolicy = v1.ServiceExternalTrafficPolicyLocal
	if err := lbs.UpdateLoadBalancer(e.ctx, "kubernetes", s, append(nodes, knode("w3", w3))); err != nil {
		t.Fatal(err)
	}
	if got := members(e.lb(t, lb.Name)); got != "tcp/8080→30081:w2 udp/53→30053:w2" {
		t.Errorf("local members %s", got)
	}

	// Someone else's load balancer with the name of Service "other": not taken, not deleted.
	if err := e.s.Admin.Send(e.ctx, "POST", "/load-balancers", map[string]any{"name": "k8s-c1-web-other",
		"spec": map[string]any{"network": "k8s", "listeners": []any{map[string]any{"protocol": "tcp", "port": 443}}}}, nil); err != nil {
		t.Fatal(err)
	}
	other := svc("other", "uid-2", tcp(443, 30443))
	if _, err := lbs.EnsureLoadBalancer(e.ctx, "kubernetes", other, nodes); err == nil ||
		!strings.Contains(err.Error(), "already exists") {
		t.Errorf("someone else's load balancer: %v", err)
	}
	if _, exists, err := lbs.GetLoadBalancer(e.ctx, "kubernetes", other); err != nil || exists {
		t.Errorf("someone else's counts as ours: %v %v", exists, err)
	}
	if err := lbs.EnsureLoadBalancerDeleted(e.ctx, "kubernetes", other); err != nil {
		t.Fatal(err)
	}
	if foreign := e.lb(t, "k8s-c1-web-other"); len(foreign.Spec.Listeners) != 1 || foreign.Spec.Listeners[0].Port != 443 {
		t.Errorf("someone else's load balancer changed: %+v", foreign.Spec)
	}

	// A fixed VIP cannot be patched in: the load balancer is made again with it.
	s.Annotations = map[string]string{AnnotationVIP: "10.77.0.200"}
	if _, err := lbs.EnsureLoadBalancer(e.ctx, "kubernetes", s, nodes); err != nil {
		t.Fatal(err)
	}
	if fixed := e.lb(t, lb.Name); fixed.ID == lb.ID || fixed.Spec.VIP != "10.77.0.200" {
		t.Errorf("fixed VIP: %s %s", fixed.ID, fixed.Spec.VIP)
	}
	// A Service deleted and made again under the same name (new UID): its old load balancer is a
	// leftover of this cluster and is replaced.
	s = svc("nginx", "uid-3", tcp(80, 30080))
	if _, err := lbs.EnsureLoadBalancer(e.ctx, "kubernetes", s, nodes); err != nil {
		t.Fatal(err)
	}
	lb = e.lb(t, lb.Name)
	if lb.Labels[naming.ServiceUIDLabel] != "uid-3" || lb.Spec.VIP == "10.77.0.200" {
		t.Errorf("leftover not replaced: %v %s", lb.Labels, lb.Spec.VIP)
	}

	// Delete: a Service of the same name with another UID leaves it; the Service itself deletes it.
	if err := lbs.EnsureLoadBalancerDeleted(e.ctx, "kubernetes", svc("nginx", "uid-9")); err != nil {
		t.Fatal(err)
	}
	e.lb(t, lb.Name)
	if err := lbs.EnsureLoadBalancerDeleted(e.ctx, "kubernetes", s); err != nil {
		t.Fatal(err)
	}
	if _, err := e.s.Admin.LoadBalancerByName(e.ctx, lb.Name); !orbclient.IsNotFound(err) {
		t.Errorf("deleted load balancer: %v", err)
	}
	if err := lbs.EnsureLoadBalancerDeleted(e.ctx, "kubernetes", s); err != nil {
		t.Errorf("second delete: %v", err)
	}
	if _, exists, err := lbs.GetLoadBalancer(e.ctx, "kubernetes", s); err != nil || exists {
		t.Errorf("get after delete: %v %v", exists, err)
	}
}
