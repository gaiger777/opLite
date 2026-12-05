package ccm

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
	"time"

	v1 "k8s.io/api/core/v1"
	discoveryv1 "k8s.io/api/discovery/v1"
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/apimachinery/pkg/types"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

const (
	vm1 = "0190a0b0-0000-7000-8000-000000000001"
	vm2 = "0190a0b0-0000-7000-8000-000000000002"
	vm3 = "0190a0b0-0000-7000-8000-000000000003"
)

func instance(id, name string, nics ...orbclient.NIC) *orbclient.Instance {
	return &orbclient.Instance{ID: id, Name: name, Spec: orbclient.InstanceSpec{NICs: nics}}
}

func guest(state string, nics ...orbclient.GuestNIC) *orbclient.GuestInfo {
	return &orbclient.GuestInfo{State: state, Info: &orbclient.GuestDetails{Interfaces: nics}}
}

func fip(vm, address string) orbclient.FloatingIP {
	var f orbclient.FloatingIP
	f.Spec.Address = address
	if vm != "" {
		f.Spec.Target = &orbclient.NICRef{VM: vm, MAC: "52:54:00:00:00:01"}
	}
	return f
}

func addrs(a []v1.NodeAddress) string {
	var out []string
	for _, x := range a {
		out = append(out, string(x.Type)+"="+x.Address)
	}
	return strings.Join(out, " ")
}

// SDN addresses first; the guest agent only without them, only on the VM's own NICs (by MAC) and
// without loopback/link-local; floating IPs of this VM are ExternalIP; the VM name is Hostname.
func TestAddressChoice(t *testing.T) {
	sdn := instance(vm1, "w1",
		orbclient.NIC{Network: "k8s", MAC: "52:54:00:00:00:01", IPs: []string{"10.0.0.5", "fd00::5"}},
		orbclient.NIC{Network: "store", MAC: "52:54:00:00:00:02", IPs: []string{"10.1.0.5"}})
	g := guest(orbclient.GuestAnswered, orbclient.GuestNIC{Name: "eth0", MAC: "52:54:00:00:00:01",
		Addresses: []orbclient.GuestAddress{{IP: "192.168.0.50", Prefix: 24}}})
	fips := []orbclient.FloatingIP{fip(vm1, "203.0.113.7"), fip(vm2, "203.0.113.8"), fip("", "203.0.113.9")}
	cases := []struct {
		name  string
		vm    *orbclient.Instance
		guest *orbclient.GuestInfo
		want  string
	}{
		{"sdn wins over the guest", sdn, g,
			"InternalIP=10.0.0.5 InternalIP=fd00::5 InternalIP=10.1.0.5 ExternalIP=203.0.113.7 Hostname=w1"},
		{"bridge VM takes the guest's addresses of its NICs", instance(vm1, "w1",
			orbclient.NIC{Network: "lan", MAC: "52:54:00:00:00:01"}), guest(orbclient.GuestAnswered,
			orbclient.GuestNIC{Name: "lo", Addresses: []orbclient.GuestAddress{{IP: "127.0.0.1", Prefix: 8}}},
			orbclient.GuestNIC{Name: "eth0", MAC: "52:54:00:00:00:01", Addresses: []orbclient.GuestAddress{
				{IP: "192.168.0.50", Prefix: 24}, {IP: "fe80::1", Prefix: 64}, {IP: "2001:db8::50", Prefix: 64}}},
			orbclient.GuestNIC{Name: "cni0", MAC: "aa:bb:cc:00:00:01", Addresses: []orbclient.GuestAddress{{IP: "10.244.0.1", Prefix: 24}}}),
			"InternalIP=192.168.0.50 InternalIP=2001:db8::50 ExternalIP=203.0.113.7 Hostname=w1"},
		{"MAC case does not matter", instance(vm2, "w2", orbclient.NIC{Network: "lan", MAC: "52:54:00:AA:00:01"}),
			guest(orbclient.GuestAnswered, orbclient.GuestNIC{Name: "eth0", MAC: "52:54:00:aa:00:01",
				Addresses: []orbclient.GuestAddress{{IP: "192.168.0.51", Prefix: 24}}}),
			"InternalIP=192.168.0.51 ExternalIP=203.0.113.8 Hostname=w2"},
		{"no agent: hostname only", instance(vm3, "w3", orbclient.NIC{Network: "lan", MAC: "52:54:00:00:00:03"}),
			&orbclient.GuestInfo{State: "no_agent"}, "Hostname=w3"},
		{"no guest answer at all", instance(vm3, "w3"), nil, "Hostname=w3"},
	}
	for _, c := range cases {
		if got := addrs(nodeAddresses(c.vm, c.guest, fips)); got != c.want {
			t.Errorf("%s:\n got %s\nwant %s", c.name, got, c.want)
		}
	}
	if !hasSDNAddresses(sdn) || hasSDNAddresses(instance(vm1, "x", orbclient.NIC{Network: "lan"})) {
		t.Error("hasSDNAddresses")
	}
}

func TestGuestCacheKeepsAnswers30s(t *testing.T) {
	calls := 0
	now := time.Unix(1000, 0)
	g := newGuestCache(func(context.Context, string) (*orbclient.GuestInfo, error) {
		calls++
		if calls == 3 {
			return nil, errors.New("node down")
		}
		return &orbclient.GuestInfo{State: orbclient.GuestAnswered}, nil
	})
	g.now = func() time.Time { return now }
	ctx := context.Background()
	for _, step := range []struct {
		advance time.Duration
		calls   int
		err     bool
	}{{0, 1, false}, {29 * time.Second, 1, false}, {time.Second, 2, false}, {30 * time.Second, 3, true}, {0, 4, false}} {
		now = now.Add(step.advance)
		_, err := g.get(ctx, vm1)
		if calls != step.calls || (err != nil) != step.err {
			t.Fatalf("after %v: calls %d err %v, want %d %v", step.advance, calls, err, step.calls, step.err)
		}
	}
}

func TestInstanceTypeAndShutdown(t *testing.T) {
	vm := orbclient.Instance{Spec: orbclient.InstanceSpec{CPU: orbclient.CPU{Sockets: 2, Cores: 2}, MemoryMiB: 3000}}
	if got := naming.InstanceType(vm.Spec.CPU.VCPUs(), vm.Spec.MemoryMiB, vm.Labels); got != "c4m3" {
		t.Errorf("instance type %s", got)
	}
	if (orbclient.CPU{Cores: 3}).VCPUs() != 3 {
		t.Error("sockets default to 1")
	}
	vm.Labels = map[string]string{naming.InstanceTypeLabel: "small"}
	if got := naming.InstanceType(vm.Spec.CPU.VCPUs(), vm.Spec.MemoryMiB, vm.Labels); got != "small" {
		t.Errorf("instance type label %s", got)
	}
	for phase, want := range map[string]bool{"stopped": true, "failed": true, "running": false,
		"migrating": false, "starting": false, "stopping": false} {
		if isShutdown(phase) != want {
			t.Errorf("shutdown(%s) = %v", phase, !want)
		}
	}
}

func node(name, vm string, labels map[string]string) *v1.Node {
	n := &v1.Node{ObjectMeta: metav1.ObjectMeta{Name: name, Labels: labels}}
	if vm != "" {
		n.Spec.ProviderID = naming.ProviderID(vm)
	}
	return n
}

func service(ports ...v1.ServicePort) *v1.Service {
	return &v1.Service{
		ObjectMeta: metav1.ObjectMeta{Namespace: "web", Name: "nginx", UID: types.UID("uid-1")},
		Spec:       v1.ServiceSpec{Type: v1.ServiceTypeLoadBalancer, Ports: ports},
	}
}

func tcp(port, nodePort int32) v1.ServicePort {
	return v1.ServicePort{Protocol: v1.ProtocolTCP, Port: port, NodePort: nodePort}
}

func lbInputFor(svc *v1.Service, nodes ...*v1.Node) lbInput {
	vms := map[string]*orbclient.Instance{}
	for i, id := range []string{vm1, vm2, vm3} {
		mac := "52:54:00:00:00:0" + string(rune('1'+i))
		vms[id] = instance(id, "w", orbclient.NIC{Network: "other", MAC: "52:54:00:ff:00:01"},
			orbclient.NIC{Network: "k8s", MAC: mac})
	}
	return lbInput{
		cfg:     &Config{Cluster: "c1", LBNetwork: "k8s"},
		folder:  "f1",
		service: svc,
		nodes:   nodes,
		vms:     vms,
	}
}

func memberVMs(l orbclient.LBListener) string {
	var out []string
	for _, m := range l.Members {
		out = append(out, m.VM[len(m.VM)-1:]+"/"+m.MAC[len(m.MAC)-2:])
	}
	return strings.Join(out, ",")
}

// Listeners = Service ports (TCP with a TCP check of the nodePort, UDP without), members = the lbNetwork
// NICs of this cluster's node VMs on the nodePort, labels that make it the Service's.
func TestDesiredLoadBalancer(t *testing.T) {
	svc := service(tcp(80, 30080), v1.ServicePort{Protocol: v1.ProtocolUDP, Port: 53, NodePort: 30053})
	in := lbInputFor(svc, node("n2", vm2, nil), node("n1", vm1, nil),
		node("foreign", "0190a0b0-0000-7000-8000-0000000000ff", nil), node("unset", "", nil))
	lb, err := desiredLB(in)
	if err != nil {
		t.Fatal(err)
	}
	if lb.Name != "k8s-c1-web-nginx" || lb.Spec.Network != "k8s" || lb.Spec.Folder != "f1" ||
		lb.Spec.External != nil || lb.Spec.VIP != "" || lb.Spec.AffinitySecs != nil {
		t.Errorf("spec %+v", lb.Spec)
	}
	want := map[string]string{naming.ClusterLabel: "c1", naming.ServiceLabel: "web/nginx",
		naming.ServiceUIDLabel: "uid-1", naming.ManagedByLabel: "kubernetes"}
	if !reflect.DeepEqual(lb.Labels, want) {
		t.Errorf("labels %v", lb.Labels)
	}
	if len(lb.Spec.Listeners) != 2 {
		t.Fatalf("listeners %+v", lb.Spec.Listeners)
	}
	l80, l53 := lb.Spec.Listeners[0], lb.Spec.Listeners[1]
	if l80.Protocol != "tcp" || l80.Port != 80 || l80.Health == nil || *l80.Health != health ||
		memberVMs(l80) != "1/01,2/02" || l80.Members[0].Port != 30080 {
		t.Errorf("tcp listener %+v %s", l80, memberVMs(l80))
	}
	if l53.Protocol != "udp" || l53.Health != nil || l53.Members[1].Port != 30053 {
		t.Errorf("udp listener %+v", l53)
	}
	if health.IntervalSecs != 5 {
		t.Error("health interval is 5s (design §9.2)")
	}

	svc.Spec.Ports = []v1.ServicePort{{Protocol: v1.ProtocolSCTP, Port: 9, NodePort: 30009}}
	if _, err := desiredLB(in); err == nil || !strings.Contains(err.Error(), "SCTP") {
		t.Errorf("sctp: %v", err)
	}
	svc.Spec.Ports = []v1.ServicePort{{Protocol: v1.ProtocolTCP, Port: 9}}
	if _, err := desiredLB(in); err == nil || !strings.Contains(err.Error(), "nodePort") {
		t.Errorf("no nodePort: %v", err)
	}
}

// externalTrafficPolicy: Local keeps only the endpoint nodes; the node-selector annotation and the
// exclude label pick nodes; ClientIP affinity takes the timeout (capped at 65535).
func TestDesiredLoadBalancerNodesAndAffinity(t *testing.T) {
	svc := service(tcp(80, 30080))
	nodes := []*v1.Node{node("n1", vm1, map[string]string{"pool": "edge"}), node("n2", vm2, nil),
		node("n3", vm3, map[string]string{"pool": "edge", excludeLabel: ""})}
	in := lbInputFor(svc, nodes...)
	in.endpointNodes = map[string]bool{"n2": true, "n3": true}
	lb, err := desiredLB(in)
	if err != nil || memberVMs(lb.Spec.Listeners[0]) != "2/02" {
		t.Errorf("local: %v %v", lb, err)
	}
	in.endpointNodes = map[string]bool{}
	if lb, _ = desiredLB(in); len(lb.Spec.Listeners[0].Members) != 0 {
		t.Errorf("no endpoints → no members: %+v", lb.Spec.Listeners[0])
	}
	in.endpointNodes = nil
	svc.Annotations = map[string]string{AnnotationNodeSelector: "pool=edge"}
	if lb, _ = desiredLB(in); memberVMs(lb.Spec.Listeners[0]) != "1/01" {
		t.Errorf("node-selector: %s", memberVMs(lb.Spec.Listeners[0]))
	}
	svc.Annotations[AnnotationNodeSelector] = "pool in (("
	if _, err := desiredLB(in); err == nil {
		t.Error("bad selector")
	}
	svc.Annotations = nil
	svc.Spec.SessionAffinity = v1.ServiceAffinityClientIP
	if lb, _ = desiredLB(in); lb.Spec.AffinitySecs == nil || *lb.Spec.AffinitySecs != 10800 {
		t.Errorf("default affinity %v", lb.Spec.AffinitySecs)
	}
	secs := int32(86400)
	svc.Spec.SessionAffinityConfig = &v1.SessionAffinityConfig{ClientIP: &v1.ClientIPConfig{TimeoutSeconds: &secs}}
	if lb, _ = desiredLB(in); *lb.Spec.AffinitySecs != MaxAffinitySecs {
		t.Errorf("capped affinity %v", *lb.Spec.AffinitySecs)
	}
}

// More than 16 ports or 64 member nodes is a LimitError naming the way out.
func TestDesiredLoadBalancerLimits(t *testing.T) {
	var ports []v1.ServicePort
	for i := range MaxListeners + 1 {
		ports = append(ports, tcp(int32(80+i), int32(30080+i)))
	}
	var le *LimitError
	if _, err := desiredLB(lbInputFor(service(ports...))); !errors.As(err, &le) || !strings.Contains(err.Error(), "17 ports") {
		t.Errorf("listeners: %v", err)
	}
	in := lbInputFor(service(ports[:MaxListeners]...))
	if _, err := desiredLB(in); err != nil {
		t.Errorf("16 listeners: %v", err)
	}
	in = lbInputFor(service(tcp(80, 30080)))
	for i := range MaxMembers + 1 {
		id := "0190a0b0-0000-7000-8000-1000000000" + string(rune('a'+i/16)) + string("0123456789abcdef"[i%16])
		in.vms[id] = instance(id, "w", orbclient.NIC{Network: "k8s", MAC: "52:54:00:00:01:01"})
		in.nodes = append(in.nodes, node("n"+id, id, nil))
	}
	if _, err := desiredLB(in); !errors.As(err, &le) || !strings.Contains(err.Error(), AnnotationNodeSelector) {
		t.Errorf("members: %v", err)
	}
	in.nodes = in.nodes[:MaxMembers]
	if _, err := desiredLB(in); err != nil {
		t.Errorf("64 members: %v", err)
	}
}

// The external VIP comes from the annotation or the default network; fixed addresses from the
// annotations or the deprecated spec.loadBalancerIP.
func TestDesiredLoadBalancerAddresses(t *testing.T) {
	cases := []struct {
		name       string
		defaultNet string
		ann        map[string]string
		lbIP       string
		vip, ext   string
		extIP      string
		err        string
	}{
		{name: "internal only"},
		{name: "default external", defaultNet: "public", ext: "public"},
		{name: "annotation network", defaultNet: "public", ann: map[string]string{AnnotationExternalNetwork: "dmz"}, ext: "dmz"},
		{name: "annotation turns it off", defaultNet: "public", ann: map[string]string{AnnotationExternalNetwork: ""}},
		{name: "fixed both", defaultNet: "public", ann: map[string]string{AnnotationVIP: "10.0.0.10", AnnotationExternalIP: "203.0.113.10"},
			vip: "10.0.0.10", ext: "public", extIP: "203.0.113.10"},
		{name: "loadBalancerIP is the external IP", defaultNet: "public", lbIP: "203.0.113.11", ext: "public", extIP: "203.0.113.11"},
		{name: "loadBalancerIP is the VIP without external", lbIP: "10.0.0.11", vip: "10.0.0.11"},
		{name: "annotation wins over loadBalancerIP", defaultNet: "public", lbIP: "203.0.113.11",
			ann: map[string]string{AnnotationExternalIP: "203.0.113.12"}, ext: "public", extIP: "203.0.113.12"},
		{name: "external IP needs a network", ann: map[string]string{AnnotationExternalIP: "203.0.113.12"}, err: "external network"},
		{name: "not IPv4", ann: map[string]string{AnnotationVIP: "fd00::1"}, err: "IPv4"},
	}
	for _, c := range cases {
		svc := service(tcp(80, 30080))
		svc.Annotations = c.ann
		svc.Spec.LoadBalancerIP = c.lbIP
		in := lbInputFor(svc)
		in.cfg.ExternalNetwork = c.defaultNet
		lb, err := desiredLB(in)
		if c.err != "" {
			if err == nil || !strings.Contains(err.Error(), c.err) {
				t.Errorf("%s: error %v", c.name, err)
			}
			continue
		}
		if err != nil {
			t.Errorf("%s: %v", c.name, err)
			continue
		}
		ext, extIP := "", ""
		if e := lb.Spec.External; e != nil {
			ext, extIP = e.Network, e.IP
		}
		if lb.Spec.VIP != c.vip || ext != c.ext || extIP != c.extIP {
			t.Errorf("%s: vip %q external %q %q", c.name, lb.Spec.VIP, ext, extIP)
		}
	}
}

// A load balancer is the Service's only with its cluster and UID labels; an earlier Service's of the
// same name in this cluster is a leftover to replace.
func TestOwnerAndPatch(t *testing.T) {
	svc := service(tcp(80, 30080))
	lb := &orbclient.LoadBalancer{Labels: map[string]string{naming.ClusterLabel: "c1",
		naming.ServiceLabel: "web/nginx", naming.ServiceUIDLabel: "uid-1"}}
	if owner(lb, "c1", svc) != "" || leftover(lb, "c1", svc) {
		t.Error("own")
	}
	lb.Labels[naming.ServiceUIDLabel] = "uid-0"
	if owner(lb, "c1", svc) == "" || !leftover(lb, "c1", svc) {
		t.Error("leftover")
	}
	if owner(lb, "c2", svc) == "" || leftover(lb, "c2", svc) {
		t.Error("another cluster")
	}
	if owner(&orbclient.LoadBalancer{}, "c1", svc) == "" || leftover(&orbclient.LoadBalancer{}, "c1", svc) {
		t.Error("unlabelled")
	}

	have := orbclient.LoadBalancerSpec{Network: "k8s", VIP: "10.0.0.5",
		External:  &orbclient.LBExternal{Network: "public", IP: "203.0.113.5"},
		Listeners: []orbclient.LBListener{{Protocol: "tcp", Port: 80}}}
	want := have
	want.VIP = ""
	want.External = &orbclient.LBExternal{Network: "public"}
	if needsPatch(&have, &want) || !sameNetworking(&have, &want) {
		t.Error("picked addresses are kept")
	}
	want.External.IP = "203.0.113.6"
	if !needsPatch(&have, &want) {
		t.Error("new external IP")
	}
	want.External = nil
	if !needsPatch(&have, &want) {
		t.Error("external removed")
	}
	want = have
	want.Listeners = []orbclient.LBListener{{Protocol: "tcp", Port: 8080}}
	if !needsPatch(&have, &want) {
		t.Error("port changed")
	}
	secs := 10
	want = have
	want.AffinitySecs = &secs
	if !needsPatch(&have, &want) {
		t.Error("affinity")
	}
	want = have
	want.VIP = "10.0.0.6"
	if sameNetworking(&have, &want) {
		t.Error("new fixed VIP needs a new load balancer")
	}
	want.VIP, want.Network = "", "k8s2"
	if sameNetworking(&have, &want) {
		t.Error("new network needs a new load balancer")
	}
	s := status(&orbclient.LoadBalancer{Spec: have})
	if len(s.Ingress) != 2 || s.Ingress[0].IP != "203.0.113.5" || s.Ingress[1].IP != "10.0.0.5" {
		t.Errorf("status %+v", s)
	}
}

func TestEndpointNodes(t *testing.T) {
	no, yes := false, true
	name := func(s string) *string { return &s }
	slices := []*discoveryv1.EndpointSlice{
		{Endpoints: []discoveryv1.Endpoint{{NodeName: name("n1")}, {NodeName: name("n2"), Conditions: discoveryv1.EndpointConditions{Ready: &no}}}},
		{Endpoints: []discoveryv1.Endpoint{{NodeName: name("n3"), Conditions: discoveryv1.EndpointConditions{Ready: &yes}}, {}}},
	}
	if got := nodeSetKey(endpointNodesOf(slices)); got != "n1,n3" {
		t.Errorf("endpoint nodes %s", got)
	}
	l := newLoadBalancers(nil)
	svc := service()
	if l.changed(svc, map[string]bool{"n1": true}) {
		t.Error("a Service not made yet has not changed")
	}
	l.remember(svc, map[string]bool{"n1": true})
	if l.changed(svc, map[string]bool{"n1": true}) || !l.changed(svc, map[string]bool{"n1": true, "n2": true}) {
		t.Error("changed")
	}
	l.forget(svc)
	if l.changed(svc, map[string]bool{}) {
		t.Error("forgotten")
	}
	svc.Spec.ExternalTrafficPolicy = v1.ServiceExternalTrafficPolicyLocal
	if !isLocalLB(svc) {
		t.Error("local")
	}
	class := "metallb"
	svc.Spec.LoadBalancerClass = &class
	if isLocalLB(svc) {
		t.Error("another class is not ours")
	}
}

func TestReadConfig(t *testing.T) {
	dir := t.TempDir()
	settings := filepath.Join(dir, "settings.yaml")
	if err := os.WriteFile(settings, []byte("lbNetwork: k8s\nlbFolder: /k8s\nexternalNetwork: public\nregion: west\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	secret := "url: \"https://o:8006\"\ntoken: \"t\"\nca_fingerprint: \"sha256:ab\"\ncluster: \"c1\"\nregion: \"lab\"\n"
	c, err := readConfig(strings.NewReader(secret), settings)
	if err != nil {
		t.Fatal(err)
	}
	want := Config{URL: "https://o:8006", Token: "t", CAFingerprint: "sha256:ab", Cluster: "c1", Region: "west",
		LBNetwork: "k8s", LBFolder: "/k8s", ExternalNetwork: "public"}
	if *c != want {
		t.Errorf("config %+v", *c)
	}
	if _, err := readConfig(strings.NewReader("url: x\n"), ""); err == nil || !strings.Contains(err.Error(), "cluster, token") {
		t.Errorf("missing: %v", err)
	}
}
