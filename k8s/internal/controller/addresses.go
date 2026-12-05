package controller

import (
	"context"
	"net"
	"sort"
	"strconv"
	"strings"

	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// addresses are a machine's addresses (design §10.3 — the CCM's sources): the host name, the SDN
// addresses Orbivisor gave the NICs, the static cloud-init addresses, then what the guest agent
// reports (loopback and link-local left out). guest may be nil.
func addresses(v *vm, guest *guestInfo) []clusterv1.MachineAddress {
	out := []clusterv1.MachineAddress{{Type: clusterv1.MachineHostName, Address: v.Name}}
	seen := map[string]bool{}
	add := func(ip string) {
		parsed := net.ParseIP(ip)
		if parsed == nil || parsed.IsLoopback() || parsed.IsLinkLocalUnicast() || seen[parsed.String()] {
			return
		}
		seen[parsed.String()] = true
		out = append(out, clusterv1.MachineAddress{Type: clusterv1.MachineInternalIP, Address: parsed.String()})
	}
	for _, n := range v.Spec.Nics {
		for _, ip := range n.IPs {
			add(ip)
		}
	}
	if ci := v.Spec.CloudInit; ci != nil {
		for _, n := range ci.Networks {
			for _, c := range []*ipConfig{n.IPv4, n.IPv6} {
				if c != nil && c.Mode == "static" {
					add(strings.SplitN(c.Address, "/", 2)[0])
				}
			}
		}
	}
	if guest != nil && guest.Info != nil {
		ifaces := guest.Info.Interfaces
		sort.SliceStable(ifaces, func(i, j int) bool { return ifaces[i].Name < ifaces[j].Name })
		for _, i := range ifaces {
			if i.Name == "lo" {
				continue
			}
			for _, a := range i.Addresses {
				add(a.IP)
			}
		}
	}
	return out
}

// memberNIC is the NIC of a control plane VM the endpoint load balancer sends to: the first NIC on the
// VIP network, else the first NIC. ok is false for a VM without a NIC MAC.
func memberNIC(v *vm, network string) (mac string, ok bool) {
	for _, n := range v.Spec.Nics {
		if n.Network == network && n.MAC != nil {
			return *n.MAC, true
		}
	}
	for _, n := range v.Spec.Nics {
		if n.MAC != nil {
			return *n.MAC, true
		}
	}
	return "", false
}

// syncMembers sets the endpoint load balancer's members to the running control plane VMs of the
// cluster (the Orbivisor labels are the source: a VM made by any reconcile counts), leaving out the
// VM except (a machine being deleted). Members change under the cluster's lock, so concurrent machine
// reconciles do not undo each other's change.
func (o *Orbivisor) syncMembers(ctx context.Context, s *session, oc *infrav1.OrbivisorCluster, except string) error {
	lbs := oc.Status.LoadBalancer
	lbSpec := oc.Spec.Endpoint.LoadBalancer
	if lbs == nil || lbs.ID == "" || lbSpec == nil {
		return nil
	}
	l := o.lock(s.cluster)
	l.Lock()
	defer l.Unlock()
	vms, err := s.vms(ctx, map[string]string{naming.ClusterLabel: s.cluster, naming.RoleLabel: roleControlPlane})
	if err != nil {
		return err
	}
	port := oc.Spec.EndpointPort()
	var members []lbMember
	for i := range vms {
		v := &vms[i]
		if v.ID == except || v.Status.Phase != phaseRunning {
			continue
		}
		if mac, ok := memberNIC(v, lbSpec.Network); ok {
			members = append(members, lbMember{VM: v.ID, MAC: mac, Port: port})
		}
	}
	sort.Slice(members, func(i, j int) bool { return members[i].VM < members[j].VM })
	lb, err := s.loadBalancer(ctx, lbs.ID)
	if err != nil {
		return err
	}
	listener := lbListener{Protocol: "tcp", Port: port, Health: &lbHealth{}}
	for _, have := range lb.Spec.Listeners {
		if have.Protocol == "tcp" && have.Port == port {
			listener = have
		}
	}
	if sameMembers(listener.Members, members) && len(lb.Spec.Listeners) == 1 {
		return nil
	}
	listener.Members = members
	return s.patchLoadBalancer(ctx, lbs.ID, lbPatch{Listeners: []lbListener{listener}})
}

func sameMembers(a, b []lbMember) bool {
	if len(a) != len(b) {
		return false
	}
	key := func(m lbMember) string { return m.VM + "/" + strings.ToLower(m.MAC) + "/" + strconv.Itoa(int(m.Port)) }
	set := map[string]bool{}
	for _, m := range a {
		set[key(m)] = true
	}
	for _, m := range b {
		if !set[key(m)] {
			return false
		}
	}
	return true
}
