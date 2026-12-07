// Package naming is the one place the Kubernetes components (CSI, CCM, CAPI) take Orbivisor names from
// (design §6): provider IDs, volume and snapshot names, disk serials and WWNs, labels, topology keys,
// load balancer names and instance types. The server fills a disk's serial and WWN with the same rule
// (crates/orbivisor-api/src/vm_disks.rs) so the CSI node plugin finds a disk without credentials.
package naming

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"strings"
)

// Labels and annotations (design §6).
const (
	// ClusterLabel names the Kubernetes cluster an object belongs to; it is also the fence label of the
	// cluster's tokens (`orbivisorctl k8s credentials`).
	ClusterLabel = "k8s.orbivisor.io/cluster"
	// RoleLabel is control-plane or worker on VMs.
	RoleLabel = "k8s.orbivisor.io/role"
	// MachineLabel is <namespace>/<name> of the CAPI Machine on its VM.
	MachineLabel = "k8s.orbivisor.io/machine"
	// InstanceTypeLabel on a template VM overrides the computed instance type.
	InstanceTypeLabel = "k8s.orbivisor.io/instance-type"
	// PVCLabel is <namespace>/<name> of the claim a CSI volume was made for.
	PVCLabel = "csi.orbivisor.io/pvc"
	// PVLabel is the PersistentVolume name of a CSI volume.
	PVLabel = "csi.orbivisor.io/pv"
	// SourceLabel is where a CSI volume's contents came from: snapshot/<id> or volume/<id> (the server
	// does not keep a copy's source; an idempotent CreateVolume compares it).
	SourceLabel = "csi.orbivisor.io/source"
	// ServiceLabel is <namespace>/<name> of the Service a load balancer serves.
	ServiceLabel = "k8s.orbivisor.io/service"
	// ServiceUIDLabel is the UID of that Service (a load balancer is deleted only for its own Service).
	ServiceUIDLabel = "k8s.orbivisor.io/service-uid"
	// ManagedByLabel marks objects Kubernetes manages (the web shows a chip).
	ManagedByLabel = "orbivisor.io/managed-by"
	// ManagedByValue is the ManagedByLabel value.
	ManagedByValue = "kubernetes"
	// HostLabel is the Kubernetes node label with the Orbivisor node a VM runs on.
	HostLabel = "node.orbivisor.io/host"
	// ZoneNodeLabel is the Orbivisor node label read as the zone.
	ZoneNodeLabel = "zone"
)

// Topology keys of the CSI driver (design §8.3).
const (
	TopologyRegion = "topology.csi.orbivisor.io/region"
	TopologyNode   = "topology.csi.orbivisor.io/node"
)

// DriverName is the CSI driver name.
const DriverName = "csi.orbivisor.io"

// ProviderIDPrefix starts every provider ID.
const ProviderIDPrefix = "orbivisor://"

// MaxNameLen is the longest Orbivisor resource name.
const MaxNameLen = 63

// ProviderID is the Kubernetes node providerID of the VM with this id: orbivisor://<vm-uuid>.
func ProviderID(vmID string) string {
	return ProviderIDPrefix + strings.ToLower(vmID)
}

// ParseProviderID returns the VM id of a providerID (an error for another provider or a bad id).
func ParseProviderID(providerID string) (string, error) {
	id, ok := strings.CutPrefix(providerID, ProviderIDPrefix)
	if !ok {
		return "", fmt.Errorf("providerID %q does not start with %s", providerID, ProviderIDPrefix)
	}
	id = strings.ToLower(id)
	if _, err := uuidHex(id); err != nil {
		return "", fmt.Errorf("providerID %q: %w", providerID, err)
	}
	return id, nil
}

// NodeID is the CSI node id of the VM with this id (the lowercase VM UUID — DMI product_uuid).
func NodeID(vmID string) string {
	return strings.ToLower(strings.TrimSpace(vmID))
}

// uuidHex is the 32 hex digits of a UUID string (with or without dashes).
func uuidHex(id string) (string, error) {
	h := strings.ToLower(strings.ReplaceAll(id, "-", ""))
	if len(h) != 32 {
		return "", fmt.Errorf("%q is not a UUID", id)
	}
	if _, err := hex.DecodeString(h); err != nil {
		return "", fmt.Errorf("%q is not a UUID", id)
	}
	return h, nil
}

// Serial is the disk serial of a volume: "ov" + the last 18 hex digits of its id (20 bytes, the
// virtio-blk limit). Volume ids are UUIDv7: the head is the millisecond, the tail the counter and
// random bits, so only the tail tells apart volumes made in the same millisecond.
func Serial(volumeID string) (string, error) {
	h, err := uuidHex(volumeID)
	if err != nil {
		return "", err
	}
	return "ov" + h[len(h)-18:], nil
}

// WWN is the disk WWN of a volume as the API writes it: NAA-5, "0x5" + the last 15 hex digits of
// its id. The guest finds the disk as /dev/disk/by-id/wwn-<WWN>.
func WWN(volumeID string) (string, error) {
	h, err := uuidHex(volumeID)
	if err != nil {
		return "", err
	}
	return "0x5" + h[len(h)-15:], nil
}

// ValidName reports whether s is a valid Orbivisor resource name: 1-63 lowercase letters, digits and
// '-', not starting or ending with '-'.
func ValidName(s string) bool {
	if len(s) == 0 || len(s) > MaxNameLen || s[0] == '-' || s[len(s)-1] == '-' {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

// Name turns a name the container orchestrator gave (pvc-<uid>, snapshot-<uid>, a Machine name) into
// an Orbivisor name. A valid name stays as it is (it is the idempotency key, design §7.8). Anything
// else is lowercased, its other characters become '-', and it gets a '-' and 8 hex digits of the
// SHA-256 of the original — cut so the whole is at most 63 — so two different inputs do not meet.
func Name(s string) string {
	if ValidName(s) {
		return s
	}
	return withHash(sanitize(s), s)
}

// LoadBalancerName is the load balancer of a Service: k8s-<cluster>-<namespace>-<service>, with a
// hash tail when that is longer than 63 or not a valid name.
func LoadBalancerName(cluster, namespace, service string) string {
	return Name("k8s-" + cluster + "-" + namespace + "-" + service)
}

// sanitize lowercases s, turns other characters into '-' and squeezes runs of '-'.
func sanitize(s string) string {
	var b strings.Builder
	dash := false
	for _, r := range strings.ToLower(s) {
		ok := r >= 'a' && r <= 'z' || r >= '0' && r <= '9'
		if !ok {
			if !dash && b.Len() > 0 {
				b.WriteByte('-')
			}
			dash = true
			continue
		}
		dash = false
		b.WriteRune(r)
	}
	return strings.TrimRight(b.String(), "-")
}

// withHash is prefix cut to fit + '-' + 8 hex digits of SHA-256(original).
func withHash(prefix, original string) string {
	sum := sha256.Sum256([]byte(original))
	tail := hex.EncodeToString(sum[:4])
	limit := MaxNameLen - 1 - len(tail)
	if len(prefix) > limit {
		prefix = strings.TrimRight(prefix[:limit], "-")
	}
	if prefix == "" {
		return "k8s-" + tail
	}
	return prefix + "-" + tail
}

// InstanceType is the Kubernetes instance type of a VM: the template's InstanceTypeLabel when set,
// else c<vCPUs>m<memory GiB, rounded up> (c2m4).
func InstanceType(vcpus int, memoryMiB uint64, labels map[string]string) string {
	if t := labels[InstanceTypeLabel]; t != "" {
		return t
	}
	return fmt.Sprintf("c%dm%d", vcpus, (memoryMiB+1023)/1024)
}

// Zone is the topology zone of an Orbivisor node: its "zone" label, else its name.
func Zone(nodeName string, nodeLabels map[string]string) string {
	if z := nodeLabels[ZoneNodeLabel]; z != "" {
		return z
	}
	return nodeName
}

// ClusterSelector is the label filter for a Kubernetes cluster's objects (?label=k=v).
func ClusterSelector(cluster string) map[string]string {
	return map[string]string{ClusterLabel: cluster}
}
