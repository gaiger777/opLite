package controller

import (
	"sort"
	"strings"

	"k8s.io/utils/ptr"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// usable reports a node that runs VMs (not a witness, not in maintenance).
func usable(n node) bool { return !n.Spec.Witness && !n.Spec.Maintenance }

// failureDomains are the zones of the nodes (the label `zone`, else the node name — design §10.2): one
// failure domain per zone, each fit for the control plane, with its nodes as attribute.
func failureDomains(nodes []node) []clusterv1.FailureDomain {
	byZone := map[string][]string{}
	for _, n := range nodes {
		if !usable(n) {
			continue
		}
		z := naming.Zone(n.Name, n.Labels)
		byZone[z] = append(byZone[z], n.Name)
	}
	zones := make([]string, 0, len(byZone))
	for z := range byZone {
		zones = append(zones, z)
	}
	sort.Strings(zones)
	out := make([]clusterv1.FailureDomain, 0, len(zones))
	for _, z := range zones {
		names := byZone[z]
		sort.Strings(names)
		out = append(out, clusterv1.FailureDomain{
			Name:         z,
			ControlPlane: ptr.To(true),
			Attributes:   map[string]string{"nodes": strings.Join(names, ",")},
		})
	}
	return out
}

// pickNode chooses the node of a new machine VM in failure domain zone: the usable node of the zone
// that runs the fewest of peers (the cluster's control plane VMs when spreading the control plane,
// else all its VMs), by name on ties. "" (let Orbivisor choose) when there is no zone or no node in it.
func pickNode(nodes []node, zone string, peers []vm) string {
	if zone == "" {
		return ""
	}
	count := map[string]int{}
	for _, v := range peers {
		switch {
		case v.Status.Node != nil:
			count[*v.Status.Node]++
		case v.Spec.Node != nil:
			count[*v.Spec.Node]++
		}
	}
	best, bestCount := "", 0
	names := make([]node, 0, len(nodes))
	for _, n := range nodes {
		if usable(n) && naming.Zone(n.Name, n.Labels) == zone {
			names = append(names, n)
		}
	}
	sort.Slice(names, func(i, j int) bool { return names[i].Name < names[j].Name })
	for _, n := range names {
		c := count[n.ID] + count[n.Name]
		if best == "" || c < bestCount {
			best, bestCount = n.Name, c
		}
	}
	return best
}
