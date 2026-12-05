package ccm

import (
	"context"
	"fmt"

	v1 "k8s.io/api/core/v1"
	cloudprovider "k8s.io/cloud-provider"
	"k8s.io/klog/v2"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// vmOf finds a node's VM (design §9.1): by its providerID, or — before it has one — by name among
// this cluster's VMs. A VM without the cluster label is not this cluster's (the token reads every
// VM): it counts as missing. nil means there is no such VM.
func (c *Cloud) vmOf(ctx context.Context, node *v1.Node) (*orbclient.Instance, error) {
	if node.Spec.ProviderID != "" {
		id, err := naming.ParseProviderID(node.Spec.ProviderID)
		if err != nil {
			return nil, err
		}
		vm, err := c.client.Instance(ctx, id)
		if orbclient.IsNotFound(err) {
			return nil, nil
		}
		if err != nil {
			return nil, err
		}
		if vm.Labels[naming.ClusterLabel] != c.cfg.Cluster {
			klog.Warningf("orbivisor: node %s: VM %s is not labelled %s=%s; ignoring it",
				node.Name, vm.Name, naming.ClusterLabel, c.cfg.Cluster)
			return nil, nil
		}
		return vm, nil
	}
	vms, err := c.client.Instances(ctx, naming.ClusterSelector(c.cfg.Cluster))
	if err != nil {
		return nil, err
	}
	for i := range vms {
		if vms[i].Name == node.Name {
			return &vms[i], nil
		}
	}
	return nil, nil
}

// InstanceExists is false when the node's VM is gone (the node is then deleted).
func (c *Cloud) InstanceExists(ctx context.Context, node *v1.Node) (bool, error) {
	vm, err := c.vmOf(ctx, node)
	return vm != nil, err
}

// InstanceShutdown is true when the node's VM is stopped or failed (the node gets the shutdown
// taint and its pods move sooner). A migrating VM is running.
func (c *Cloud) InstanceShutdown(ctx context.Context, node *v1.Node) (bool, error) {
	vm, err := c.vmOf(ctx, node)
	if err != nil || vm == nil {
		return false, err
	}
	return isShutdown(vm.Status.Phase), nil
}

func isShutdown(phase string) bool {
	return phase == orbclient.PhaseStopped || phase == orbclient.PhaseFailed
}

// InstanceMetadata is the node's provider ID, instance type, addresses, zone (the Orbivisor node's
// zone label, else its name), region and the label node.orbivisor.io/host.
func (c *Cloud) InstanceMetadata(ctx context.Context, node *v1.Node) (*cloudprovider.InstanceMetadata, error) {
	vm, err := c.vmOf(ctx, node)
	if err != nil {
		return nil, err
	}
	if vm == nil {
		return nil, cloudprovider.InstanceNotFound
	}
	var guest *orbclient.GuestInfo
	if !hasSDNAddresses(vm) {
		if guest, err = c.guests.get(ctx, vm.ID); err != nil {
			klog.Warningf("orbivisor: node %s: guest agent addresses: %v", node.Name, err)
		}
	}
	fips, err := c.client.FloatingIPs(ctx)
	if err != nil {
		return nil, fmt.Errorf("floating IPs: %w", err)
	}
	md := &cloudprovider.InstanceMetadata{
		ProviderID:    naming.ProviderID(vm.ID),
		InstanceType:  naming.InstanceType(vm.Spec.CPU.VCPUs(), vm.Spec.MemoryMiB, vm.Labels),
		NodeAddresses: nodeAddresses(vm, guest, fips),
		Region:        c.region,
	}
	if vm.Status.Node != nil {
		hosts, err := c.hostNames(ctx)
		if err != nil {
			return nil, err
		}
		if h, ok := hosts[*vm.Status.Node]; ok {
			md.Zone = naming.Zone(h.Name, h.Labels)
			md.AdditionalLabels = map[string]string{naming.HostLabel: h.Name}
		}
	}
	return md, nil
}
