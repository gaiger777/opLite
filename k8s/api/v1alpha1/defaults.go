package v1alpha1

import (
	"net"
	"reflect"
	"strings"

	"k8s.io/apimachinery/pkg/util/validation/field"
	"k8s.io/utils/ptr"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// Default fills the cluster defaults (the defaulting webhook; the controller reads the same values
// through the getters below when the webhook did not run).
func (s *OrbivisorClusterSpec) Default() {
	if s.CredentialsRef == nil || s.CredentialsRef.Name == "" {
		s.CredentialsRef = &SecretReference{Name: DefaultCredentialsSecret}
	}
	if lb := s.Endpoint.LoadBalancer; lb != nil && lb.Port == 0 {
		lb.Port = DefaultAPIServerPort
	}
	if kv := s.Endpoint.KubeVip; kv != nil && kv.Port == 0 {
		kv.Port = DefaultAPIServerPort
	}
	if s.Placement == nil {
		s.Placement = &PlacementSpec{}
	}
	if s.Placement.SpreadControlPlane == nil {
		s.Placement.SpreadControlPlane = ptr.To(true)
	}
}

// CredentialsSecret is the name of the credentials Secret.
func (s *OrbivisorClusterSpec) CredentialsSecret() string {
	if s.CredentialsRef == nil || s.CredentialsRef.Name == "" {
		return DefaultCredentialsSecret
	}
	return s.CredentialsRef.Name
}

// SpreadsControlPlane reports placement.spreadControlPlane (default true).
func (s *OrbivisorClusterSpec) SpreadsControlPlane() bool {
	return s.Placement == nil || s.Placement.SpreadControlPlane == nil || *s.Placement.SpreadControlPlane
}

// EndpointPort is the API server port of the endpoint (default 6443).
func (s *OrbivisorClusterSpec) EndpointPort() int32 {
	var p int32
	switch {
	case s.Endpoint.LoadBalancer != nil:
		p = s.Endpoint.LoadBalancer.Port
	case s.Endpoint.KubeVip != nil:
		p = s.Endpoint.KubeVip.Port
	}
	if p == 0 {
		return DefaultAPIServerPort
	}
	return p
}

// FolderPath is the VM folder path: spec.folder, or /k8s/<cluster>.
func (s *OrbivisorClusterSpec) FolderPath(cluster string) string {
	if s.Folder != "" {
		return s.Folder
	}
	return "/k8s/" + cluster
}

// Validate checks a cluster spec (field errors under path).
func (s *OrbivisorClusterSpec) Validate(path *field.Path) field.ErrorList {
	var errs field.ErrorList
	ep := path.Child("endpoint")
	lb, kv := s.Endpoint.LoadBalancer, s.Endpoint.KubeVip
	switch {
	case lb == nil && kv == nil:
		errs = append(errs, field.Required(ep, "one of loadBalancer and kubeVip"))
	case lb != nil && kv != nil:
		errs = append(errs, field.Forbidden(ep, "loadBalancer and kubeVip are exclusive"))
	case lb != nil:
		p := ep.Child("loadBalancer")
		if !naming.ValidName(lb.Network) {
			errs = append(errs, field.Invalid(p.Child("network"), lb.Network, "must be an Orbivisor network name"))
		}
		if lb.ExternalNetwork != "" && !naming.ValidName(lb.ExternalNetwork) {
			errs = append(errs, field.Invalid(p.Child("externalNetwork"), lb.ExternalNetwork, "must be an Orbivisor network name"))
		}
		errs = append(errs, validPort(p.Child("port"), lb.Port)...)
	default:
		p := ep.Child("kubeVip")
		if net.ParseIP(kv.Address) == nil {
			errs = append(errs, field.Invalid(p.Child("address"), kv.Address, "must be an IP address"))
		}
		errs = append(errs, validPort(p.Child("port"), kv.Port)...)
	}
	if s.Folder != "" {
		segs := strings.Split(strings.TrimPrefix(s.Folder, "/"), "/")
		ok := strings.HasPrefix(s.Folder, "/")
		for _, seg := range segs {
			ok = ok && seg != ""
		}
		if !ok {
			errs = append(errs, field.Invalid(path.Child("folder"), s.Folder, "must be an absolute folder path like /k8s/prod"))
		}
	}
	if r := s.CredentialsRef; r != nil && r.Name == "" {
		errs = append(errs, field.Required(path.Child("credentialsRef", "name"), ""))
	}
	return errs
}

func validPort(p *field.Path, port int32) field.ErrorList {
	if port < 0 || port > 65535 {
		return field.ErrorList{field.Invalid(p, port, "must be 1-65535")}
	}
	return nil
}

// ValidateUpdate checks a cluster spec change: the endpoint and the folder stay (the provider does not
// move a running cluster); the credentials may change (token rotation).
func (s *OrbivisorClusterSpec) ValidateUpdate(old *OrbivisorClusterSpec, path *field.Path) field.ErrorList {
	errs := s.Validate(path)
	a, b := old.DeepCopy(), s.DeepCopy()
	a.Default()
	b.Default()
	if !reflect.DeepEqual(a.Endpoint, b.Endpoint) {
		errs = append(errs, field.Forbidden(path.Child("endpoint"), "cannot change"))
	}
	if a.Folder != b.Folder {
		errs = append(errs, field.Forbidden(path.Child("folder"), "cannot change"))
	}
	// The endpoint is filled once.
	if !old.ControlPlaneEndpoint.IsZero() && old.ControlPlaneEndpoint != s.ControlPlaneEndpoint {
		errs = append(errs, field.Forbidden(path.Child("controlPlaneEndpoint"), "cannot change once set"))
	}
	return errs
}

// Default fills the machine defaults.
func (s *OrbivisorMachineSpec) Default() {
	if s.LinkedClone == nil {
		s.LinkedClone = ptr.To(true)
	}
	if s.ScsiController == nil {
		s.ScsiController = ptr.To(true)
	}
}

// Linked reports linkedClone (default true).
func (s *OrbivisorMachineSpec) Linked() bool { return s.LinkedClone == nil || *s.LinkedClone }

// Scsi reports scsiController (default true).
func (s *OrbivisorMachineSpec) Scsi() bool { return s.ScsiController == nil || *s.ScsiController }

// Validate checks a machine spec.
func (s *OrbivisorMachineSpec) Validate(path *field.Path) field.ErrorList {
	var errs field.ErrorList
	if !naming.ValidName(s.Template) && !isUUID(s.Template) {
		errs = append(errs, field.Invalid(path.Child("template"), s.Template, "must be an Orbivisor VM name or id"))
	}
	if s.Pool != "" && !naming.ValidName(s.Pool) {
		errs = append(errs, field.Invalid(path.Child("pool"), s.Pool, "must be an Orbivisor pool name"))
	}
	if s.ProviderID != "" {
		if _, err := naming.ParseProviderID(s.ProviderID); err != nil {
			errs = append(errs, field.Invalid(path.Child("providerID"), s.ProviderID, err.Error()))
		}
	}
	if s.VCPUs < 0 {
		errs = append(errs, field.Invalid(path.Child("vcpus"), s.VCPUs, "must be positive"))
	}
	if s.MemoryMiB < 0 {
		errs = append(errs, field.Invalid(path.Child("memoryMiB"), s.MemoryMiB, "must be positive"))
	}
	if s.DiskSizeGiB < 0 {
		errs = append(errs, field.Invalid(path.Child("diskSizeGiB"), s.DiskSizeGiB, "must be positive"))
	}
	if s.Network != nil {
		for i, d := range s.Network.Devices {
			p := path.Child("network", "devices").Index(i)
			if d.Network != "" && !naming.ValidName(d.Network) {
				errs = append(errs, field.Invalid(p.Child("network"), d.Network, "must be an Orbivisor network name"))
			}
			if r := d.IPPoolRef; r != nil {
				if r.Name == "" {
					errs = append(errs, field.Required(p.Child("ipPoolRef", "name"), ""))
				}
				if r.Kind == "" {
					errs = append(errs, field.Required(p.Child("ipPoolRef", "kind"), ""))
				}
				if r.APIGroup == "" {
					errs = append(errs, field.Required(p.Child("ipPoolRef", "apiGroup"), ""))
				}
			}
		}
	}
	return errs
}

// ValidateUpdate checks a machine spec change: the spec is immutable (Cluster API replaces machines),
// except that the provider sets providerID once.
func (s *OrbivisorMachineSpec) ValidateUpdate(old *OrbivisorMachineSpec, path *field.Path) field.ErrorList {
	errs := s.Validate(path)
	a, b := old.DeepCopy(), s.DeepCopy()
	a.Default()
	b.Default()
	if a.ProviderID == "" {
		a.ProviderID = b.ProviderID
	}
	if !reflect.DeepEqual(a, b) {
		errs = append(errs, field.Forbidden(path, "is immutable (except providerID, set once)"))
	}
	return errs
}

func isUUID(s string) bool {
	if len(s) != 36 {
		return false
	}
	for i, c := range s {
		switch i {
		case 8, 13, 18, 23:
			if c != '-' {
				return false
			}
		default:
			if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F') {
				return false
			}
		}
	}
	return true
}
