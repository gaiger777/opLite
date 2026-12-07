package naming

import (
	"strings"
	"testing"
)

const volID = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"

// The serial and WWN are the server's (crates/orbivisor-api/src/vm_disks.rs default_ids_come_from_the_volume_id).
func TestSerialAndWWNMatchTheServer(t *testing.T) {
	s, err := Serial(volID)
	if err != nil || s != "ov5f8a9b0c1d2e3f4a5b" || len(s) != 20 {
		t.Fatalf("serial %q %v", s, err)
	}
	w, err := WWN(volID)
	if err != nil || w != "0x5a9b0c1d2e3f4a5b" {
		t.Fatalf("wwn %q %v", w, err)
	}
	// NAA-5: the first nibble is 5, 16 hex digits.
	if len(w) != 18 || w[2] != '5' {
		t.Fatalf("wwn %q is not NAA-5", w)
	}
	upper, _ := WWN(strings.ToUpper(volID))
	if upper != w {
		t.Fatalf("case: %q", upper)
	}
	if _, err := Serial("not-a-uuid"); err == nil {
		t.Fatal("bad id accepted")
	}
	if _, err := WWN("0193a1b2c3d47e5f8a9b0c1d2e3f4a5"); err == nil {
		t.Fatal("31 digits accepted")
	}
}

func TestProviderID(t *testing.T) {
	p := ProviderID(strings.ToUpper(volID))
	if p != "orbivisor://"+volID {
		t.Fatal(p)
	}
	id, err := ParseProviderID(p)
	if err != nil || id != volID {
		t.Fatal(id, err)
	}
	for _, bad := range []string{"proxmox://x", "orbivisor://", "orbivisor://abc", volID} {
		if _, err := ParseProviderID(bad); err == nil {
			t.Errorf("%q accepted", bad)
		}
	}
	if NodeID(" "+strings.ToUpper(volID)+"\n") != volID {
		t.Fatal("node id")
	}
}

func TestNames(t *testing.T) {
	long := "sanity-controller-create-volume-with-a-really-long-name-" + strings.Repeat("x", 40)
	cases := []struct{ in, want string }{
		{"pvc-0e0c4d6f-5ad1-4c5b-9b1d-4c8b2b7c9f11", "pvc-0e0c4d6f-5ad1-4c5b-9b1d-4c8b2b7c9f11"},
		{"snapshot-1", "snapshot-1"},
		{"a", "a"},
	}
	for _, c := range cases {
		if got := Name(c.in); got != c.want {
			t.Errorf("Name(%q) = %q, want %q", c.in, got, c.want)
		}
	}
	for _, in := range []string{long, "Sanity Volume_1", "-x-", "UPPER", "a..b", "日本", strings.Repeat("-", 70)} {
		got := Name(in)
		if !ValidName(got) {
			t.Errorf("Name(%q) = %q is not valid", in, got)
		}
		if got != Name(in) {
			t.Errorf("Name(%q) is not stable", in)
		}
	}
	if Name("UPPER") == Name("upper") {
		t.Error("UPPER and upper meet")
	}
	if Name(long) == Name(long+"y") {
		t.Error("long names meet")
	}
	if n := Name(long); len(n) != MaxNameLen || !strings.HasPrefix(n, "sanity-controller-") {
		t.Errorf("long name %q (%d)", n, len(n))
	}
	if Name("Sanity Volume_1")[:16] != "sanity-volume-1-" {
		t.Error(Name("Sanity Volume_1"))
	}
	lb := LoadBalancerName("prod", "default", "web")
	if lb != "k8s-prod-default-web" {
		t.Error(lb)
	}
	lb = LoadBalancerName("prod", "a-very-long-namespace-name-for-testing", "and-a-very-long-service-name")
	if !ValidName(lb) || len(lb) > 63 || !strings.HasPrefix(lb, "k8s-prod-a-very-long-namespace") {
		t.Error(lb)
	}
}

func TestValidName(t *testing.T) {
	for s, ok := range map[string]bool{
		"a": true, "a-b": true, "0": true, "": false, "-a": false, "a-": false, "A": false, "a_b": false,
		strings.Repeat("a", 63): true, strings.Repeat("a", 64): false,
	} {
		if ValidName(s) != ok {
			t.Errorf("ValidName(%q) != %v", s, ok)
		}
	}
}

func TestInstanceTypeAndZone(t *testing.T) {
	if got := InstanceType(2, 4096, nil); got != "c2m4" {
		t.Error(got)
	}
	if got := InstanceType(4, 3000, nil); got != "c4m3" {
		t.Error(got)
	}
	if got := InstanceType(2, 4096, map[string]string{InstanceTypeLabel: "small"}); got != "small" {
		t.Error(got)
	}
	if Zone("node1", map[string]string{"zone": "a"}) != "a" || Zone("node1", nil) != "node1" {
		t.Error("zone")
	}
	if ClusterSelector("c1")[ClusterLabel] != "c1" {
		t.Error("selector")
	}
}
