package v1alpha1

import (
	"context"
	"strings"
	"testing"

	"k8s.io/apimachinery/pkg/util/validation/field"
	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"
)

var root = field.NewPath("spec")

func errText(errs field.ErrorList) string { return errs.ToAggregate().Error() }

func TestClusterDefaults(t *testing.T) {
	var s OrbivisorClusterSpec
	if s.CredentialsSecret() != DefaultCredentialsSecret || !s.SpreadsControlPlane() || s.EndpointPort() != 6443 || s.FolderPath("c1") != "/k8s/c1" {
		t.Fatal("getters without defaults")
	}
	s.Endpoint.LoadBalancer = &LoadBalancerEndpoint{Network: "net"}
	s.Default()
	if s.CredentialsRef.Name != DefaultCredentialsSecret || s.Endpoint.LoadBalancer.Port != 6443 || !*s.Placement.SpreadControlPlane {
		t.Fatalf("%+v", s)
	}
	s = OrbivisorClusterSpec{
		Endpoint:       EndpointSpec{KubeVip: &KubeVipEndpoint{Address: "10.0.0.9", Port: 7443}},
		CredentialsRef: &SecretReference{Name: "mine"}, Folder: "/x/y",
		Placement: &PlacementSpec{SpreadControlPlane: ptr.To(false)},
	}
	s.Default()
	if s.CredentialsSecret() != "mine" || s.EndpointPort() != 7443 || s.SpreadsControlPlane() || s.FolderPath("c1") != "/x/y" {
		t.Fatalf("%+v", s)
	}
}

func TestClusterValidate(t *testing.T) {
	lb := func(n string) EndpointSpec { return EndpointSpec{LoadBalancer: &LoadBalancerEndpoint{Network: n}} }
	for _, c := range []struct {
		spec OrbivisorClusterSpec
		want string // "" = valid
	}{
		{OrbivisorClusterSpec{Endpoint: lb("k8s-net")}, ""},
		{OrbivisorClusterSpec{Endpoint: EndpointSpec{KubeVip: &KubeVipEndpoint{Address: "fd00::9"}}}, ""},
		{OrbivisorClusterSpec{}, "spec.endpoint: Required"},
		{OrbivisorClusterSpec{Endpoint: EndpointSpec{LoadBalancer: &LoadBalancerEndpoint{Network: "a"}, KubeVip: &KubeVipEndpoint{Address: "10.0.0.1"}}}, "exclusive"},
		{OrbivisorClusterSpec{Endpoint: lb("Bad Name")}, "spec.endpoint.loadBalancer.network"},
		{OrbivisorClusterSpec{Endpoint: EndpointSpec{LoadBalancer: &LoadBalancerEndpoint{Network: "a", ExternalNetwork: "-x"}}}, "externalNetwork"},
		{OrbivisorClusterSpec{Endpoint: EndpointSpec{LoadBalancer: &LoadBalancerEndpoint{Network: "a", Port: 70000}}}, "spec.endpoint.loadBalancer.port"},
		{OrbivisorClusterSpec{Endpoint: EndpointSpec{KubeVip: &KubeVipEndpoint{Address: "vip"}}}, "spec.endpoint.kubeVip.address"},
		{OrbivisorClusterSpec{Endpoint: lb("a"), Folder: "k8s/x"}, "spec.folder"},
		{OrbivisorClusterSpec{Endpoint: lb("a"), Folder: "/k8s//x"}, "spec.folder"},
		{OrbivisorClusterSpec{Endpoint: lb("a"), CredentialsRef: &SecretReference{}}, "spec.credentialsRef.name"},
	} {
		errs := c.spec.Validate(root)
		switch {
		case c.want == "" && len(errs) > 0:
			t.Errorf("%+v: %v", c.spec, errs)
		case c.want != "" && (len(errs) == 0 || !strings.Contains(errText(errs), c.want)):
			t.Errorf("%+v: %v, want %q", c.spec, errs, c.want)
		}
	}
}

// The endpoint and the folder stay; defaulted values count as unchanged; the control plane endpoint is
// set once; the credentials may change.
func TestClusterValidateUpdate(t *testing.T) {
	old := OrbivisorClusterSpec{Endpoint: EndpointSpec{LoadBalancer: &LoadBalancerEndpoint{Network: "a"}}}
	s := *old.DeepCopy()
	s.Default()
	s.CredentialsRef = &SecretReference{Name: "rotated"}
	s.ControlPlaneEndpoint = clusterv1.APIEndpoint{Host: "10.0.0.1", Port: 6443}
	if errs := s.ValidateUpdate(&old, root); len(errs) > 0 {
		t.Fatal(errs)
	}
	old = *s.DeepCopy()
	for _, change := range []func(*OrbivisorClusterSpec){
		func(s *OrbivisorClusterSpec) { s.Endpoint.LoadBalancer.Network = "b" },
		func(s *OrbivisorClusterSpec) { s.Folder = "/other" },
		func(s *OrbivisorClusterSpec) { s.ControlPlaneEndpoint.Host = "10.0.0.2" },
	} {
		n := *old.DeepCopy()
		change(&n)
		if errs := n.ValidateUpdate(&old, root); len(errs) == 0 {
			t.Errorf("allowed %+v", n)
		}
	}
}

func TestMachineDefaults(t *testing.T) {
	var s OrbivisorMachineSpec
	if !s.Linked() || !s.Scsi() {
		t.Fatal("getters")
	}
	s.Default()
	if !*s.LinkedClone || !*s.ScsiController {
		t.Fatal(s)
	}
	s = OrbivisorMachineSpec{LinkedClone: ptr.To(false), ScsiController: ptr.To(false)}
	s.Default()
	if s.Linked() || s.Scsi() {
		t.Fatal(s)
	}
}

func TestMachineValidate(t *testing.T) {
	pool := &ipamv1.IPPoolReference{APIGroup: "ipam.cluster.x-k8s.io", Kind: "InClusterIPPool", Name: "p"}
	for _, c := range []struct {
		spec OrbivisorMachineSpec
		want string
	}{
		{OrbivisorMachineSpec{Template: "ubuntu-k8s"}, ""},
		{OrbivisorMachineSpec{Template: "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b", Pool: "ceph", VCPUs: 2, MemoryMiB: 4096, DiskSizeGiB: 40,
			ProviderID: "orbivisor://0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
			Network:    &NetworkSpec{Devices: []NetworkDevice{{Network: "br"}, {IPPoolRef: pool}}}}, ""},
		{OrbivisorMachineSpec{}, "spec.template"},
		{OrbivisorMachineSpec{Template: "Ubuntu K8s"}, "spec.template"},
		{OrbivisorMachineSpec{Template: "t", Pool: "_p"}, "spec.pool"},
		{OrbivisorMachineSpec{Template: "t", ProviderID: "aws:///x"}, "spec.providerID"},
		{OrbivisorMachineSpec{Template: "t", VCPUs: -1}, "spec.vcpus"},
		{OrbivisorMachineSpec{Template: "t", MemoryMiB: -1}, "spec.memoryMiB"},
		{OrbivisorMachineSpec{Template: "t", DiskSizeGiB: -1}, "spec.diskSizeGiB"},
		{OrbivisorMachineSpec{Template: "t", Network: &NetworkSpec{Devices: []NetworkDevice{{Network: "a b"}}}}, "spec.network.devices[0].network"},
		{OrbivisorMachineSpec{Template: "t", Network: &NetworkSpec{Devices: []NetworkDevice{{}, {IPPoolRef: &ipamv1.IPPoolReference{Name: "p"}}}}}, "spec.network.devices[1].ipPoolRef.kind"},
	} {
		errs := c.spec.Validate(root)
		switch {
		case c.want == "" && len(errs) > 0:
			t.Errorf("%+v: %v", c.spec, errs)
		case c.want != "" && (len(errs) == 0 || !strings.Contains(errText(errs), c.want)):
			t.Errorf("%+v: %v, want %q", c.spec, errs, c.want)
		}
	}
}

func TestMachineValidateUpdate(t *testing.T) {
	old := OrbivisorMachineSpec{Template: "t"}
	s := *old.DeepCopy()
	s.Default()
	s.ProviderID = "orbivisor://0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"
	if errs := s.ValidateUpdate(&old, root); len(errs) > 0 {
		t.Fatal(errs)
	}
	old = *s.DeepCopy()
	for _, change := range []func(*OrbivisorMachineSpec){
		func(s *OrbivisorMachineSpec) { s.ProviderID = "orbivisor://0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5c" },
		func(s *OrbivisorMachineSpec) { s.Template = "u" },
		func(s *OrbivisorMachineSpec) { s.LinkedClone = ptr.To(false) },
	} {
		n := *old.DeepCopy()
		change(&n)
		if errs := n.ValidateUpdate(&old, root); len(errs) == 0 {
			t.Errorf("allowed %+v", n)
		}
	}
}

// The webhooks: a template may not carry a provider ID; errors are Invalid with the kind and name.
func TestWebhookErrors(t *testing.T) {
	ctx := context.Background()
	tmpl := &OrbivisorMachineTemplate{}
	tmpl.Name = "workers"
	tmpl.Spec.Template.Spec = OrbivisorMachineSpec{Template: "t", ProviderID: "orbivisor://0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"}
	_, err := MachineTemplateWebhook{}.ValidateCreate(ctx, tmpl)
	if err == nil || !strings.Contains(err.Error(), "spec.template.spec.providerID") || !strings.Contains(err.Error(), `OrbivisorMachineTemplate.infrastructure.cluster.x-k8s.io "workers" is invalid`) {
		t.Fatalf("%v", err)
	}
	ct := &OrbivisorClusterTemplate{}
	if err := (ClusterTemplateWebhook{}).Default(ctx, ct); err != nil || ct.Spec.Template.Spec.CredentialsRef == nil {
		t.Fatal(err)
	}
	if _, err := (ClusterTemplateWebhook{}).ValidateCreate(ctx, ct); err == nil {
		t.Fatal("template without endpoint")
	}
	if _, err := (ClusterWebhook{}).ValidateCreate(ctx, &OrbivisorCluster{Spec: OrbivisorClusterSpec{Endpoint: EndpointSpec{KubeVip: &KubeVipEndpoint{Address: "10.0.0.1"}}}}); err != nil {
		t.Fatal(err)
	}
}
