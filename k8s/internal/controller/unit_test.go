package controller

import (
	"errors"
	"fmt"
	"reflect"
	"strings"
	"testing"

	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

func mkNode(id, name, zone string) node {
	n := node{ID: id, Name: name}
	if zone != "" {
		n.Labels = map[string]string{"zone": zone}
	}
	return n
}

// One failure domain per zone (else per node), witnesses and nodes in maintenance left out.
func TestFailureDomains(t *testing.T) {
	w := mkNode("4", "n4", "a")
	w.Spec.Witness = true
	m := mkNode("5", "n5", "b")
	m.Spec.Maintenance = true
	got := failureDomains([]node{mkNode("2", "n2", "a"), mkNode("1", "n1", "a"), mkNode("3", "n3", ""), w, m})
	want := []clusterv1.FailureDomain{
		{Name: "a", ControlPlane: ptr.To(true), Attributes: map[string]string{"nodes": "n1,n2"}},
		{Name: "n3", ControlPlane: ptr.To(true), Attributes: map[string]string{"nodes": "n3"}},
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %+v", got)
	}
}

// The zone's node with the fewest peers, by name on ties; "" without a zone or a node in it.
func TestPickNode(t *testing.T) {
	nodes := []node{mkNode("id1", "n1", "a"), mkNode("id2", "n2", "a"), mkNode("id3", "n3", "b")}
	on := func(n string, running bool) vm {
		var v vm
		if running {
			v.Status.Node = &n
		} else {
			v.Spec.Node = &n
		}
		return v
	}
	for _, c := range []struct {
		zone  string
		peers []vm
		want  string
	}{
		{"a", nil, "n1"},
		{"a", []vm{on("id1", true)}, "n2"},
		{"a", []vm{on("n1", false), on("id2", true), on("id2", true)}, "n1"},
		{"b", []vm{on("id3", true)}, "n3"},
		{"c", nil, ""},
		{"", nil, ""},
	} {
		if got := pickNode(nodes, c.zone, c.peers); got != c.want {
			t.Errorf("zone %q peers %d: %q, want %q", c.zone, len(c.peers), got, c.want)
		}
	}
}

// Host name, SDN addresses, static cloud-init addresses, then the guest agent's — deduplicated, no
// loopback or link-local.
func TestAddresses(t *testing.T) {
	v := &vm{Name: "m1"}
	v.Spec.Nics = []nic{{Network: "n", IPs: []string{"10.0.0.5"}}}
	v.Spec.CloudInit = &struct {
		Networks []cloudInitNet `json:"networks,omitempty"`
	}{Networks: []cloudInitNet{{}, {IPv4: &ipConfig{Mode: "static", Address: "192.168.1.9/24"}, IPv6: &ipConfig{Mode: "dhcp"}}}}
	g := &guestInfo{}
	g.Info = &struct {
		Interfaces []struct {
			Name      string `json:"name"`
			Addresses []struct {
				IP     string `json:"ip"`
				Prefix int    `json:"prefix"`
			} `json:"addresses,omitempty"`
		} `json:"interfaces,omitempty"`
	}{}
	add := func(name string, ips ...string) {
		i := struct {
			Name      string `json:"name"`
			Addresses []struct {
				IP     string `json:"ip"`
				Prefix int    `json:"prefix"`
			} `json:"addresses,omitempty"`
		}{Name: name}
		for _, ip := range ips {
			i.Addresses = append(i.Addresses, struct {
				IP     string `json:"ip"`
				Prefix int    `json:"prefix"`
			}{IP: ip})
		}
		g.Info.Interfaces = append(g.Info.Interfaces, i)
	}
	add("lo", "127.0.0.1", "::1")
	add("eth0", "10.0.0.5", "fe80::1", "fd00::5")
	got := addresses(v, g)
	var s []string
	for _, a := range got {
		s = append(s, string(a.Type)+"="+a.Address)
	}
	want := "Hostname=m1 InternalIP=10.0.0.5 InternalIP=192.168.1.9 InternalIP=fd00::5"
	if strings.Join(s, " ") != want {
		t.Fatalf("got %s", strings.Join(s, " "))
	}
	if got := addresses(&vm{Name: "m2"}, nil); len(got) != 1 {
		t.Fatalf("no NICs, no guest: %+v", got)
	}
}

func TestMemberNIC(t *testing.T) {
	v := &vm{}
	v.Spec.Nics = []nic{{Network: "a"}, {Network: "b", MAC: ptr.To("02:00:00:00:00:02")}, {Network: "c", MAC: ptr.To("02:00:00:00:00:03")}}
	if mac, ok := memberNIC(v, "c"); !ok || mac != "02:00:00:00:00:03" {
		t.Errorf("VIP network NIC: %s %v", mac, ok)
	}
	if mac, ok := memberNIC(v, "x"); !ok || mac != "02:00:00:00:00:02" {
		t.Errorf("first NIC with a MAC: %s %v", mac, ok)
	}
	if _, ok := memberNIC(&vm{}, "x"); ok {
		t.Error("no NIC")
	}
}

func TestSameMembers(t *testing.T) {
	a := []lbMember{{VM: "1", MAC: "AA", Port: 6443}, {VM: "2", MAC: "bb", Port: 6443}}
	b := []lbMember{{VM: "2", MAC: "BB", Port: 6443}, {VM: "1", MAC: "aa", Port: 6443}}
	if !sameMembers(a, b) {
		t.Error("same in another order and case")
	}
	if sameMembers(a, b[:1]) || sameMembers(a, []lbMember{{VM: "1", MAC: "aa", Port: 6443}, {VM: "3", MAC: "bb", Port: 6443}}) {
		t.Error("different")
	}
}

func TestReason(t *testing.T) {
	for _, c := range []struct {
		err  error
		want string
	}{
		{&orbclient.MissingFeaturesError{Missing: []string{"x"}}, infrav1.OrbivisorTooOldReason},
		{fmt.Errorf("wrapped: %w", &errCredentials{"no secret"}), infrav1.CredentialsErrorReason},
		{&orbclient.Error{Status: 401, Code: orbclient.CodeUnauthorized}, infrav1.CredentialsErrorReason},
		{&orbclient.NameConflictError{Kind: "vm", Name: "x"}, infrav1.NameConflictReason},
		{errors.New("boom"), infrav1.OrbivisorErrorReason},
	} {
		if got := reason(c.err); got != c.want {
			t.Errorf("%v: %s, want %s", c.err, got, c.want)
		}
	}
}

// The endpoint load balancer name: k8s-<cluster>-apiserver, hashed when too long.
func TestAPIServerLB(t *testing.T) {
	if got := apiServerLB("prod"); got != "k8s-prod-apiserver" {
		t.Fatal(got)
	}
	long := apiServerLB(strings.Repeat("c", 60))
	if len(long) > 63 || !strings.HasPrefix(long, "k8s-ccc") {
		t.Fatal(long)
	}
}

func TestStaticConfig(t *testing.T) {
	a := &ipamv1.IPAddress{
		ObjectMeta: metav1.ObjectMeta{Name: "a"},
		Spec:       ipamv1.IPAddressSpec{Address: "10.1.2.3", Prefix: ptr.To[int32](24), Gateway: "10.1.2.1"},
	}
	n, err := staticConfig(a)
	if err != nil || n.IPv4 == nil || *n.IPv4 != (ipConfig{Mode: "static", Address: "10.1.2.3/24", Gateway: "10.1.2.1"}) || n.IPv6 != nil {
		t.Fatalf("%+v %v", n, err)
	}
	a.Spec.Address, a.Spec.Gateway = "fd00::3", ""
	a.Spec.Prefix = ptr.To[int32](64)
	n, err = staticConfig(a)
	if err != nil || n.IPv6 == nil || n.IPv6.Address != "fd00::3/64" || n.IPv4 != nil {
		t.Fatalf("%+v %v", n, err)
	}
	a.Spec.Prefix = nil
	if _, err := staticConfig(a); err == nil {
		t.Fatal("no prefix")
	}
}
