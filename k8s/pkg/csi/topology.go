package csi

import (
	"github.com/container-storage-interface/spec/lib/go/csi"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// volumeTopology is where a volume can be attached (design §8.3): the region for a shared pool; for a
// pool that keeps a volume on one Orbivisor node also that node — the node *id* (the CSI token cannot
// read node names, and an id does not change with a rename).
func volumeTopology(region string, pool *orbclient.Pool, v *orbclient.Volume) []*csi.Topology {
	segments := map[string]string{naming.TopologyRegion: region}
	if !pool.IsShared() && v.Status.Node != nil && *v.Status.Node != "" {
		segments[naming.TopologyNode] = *v.Status.Node
	}
	return []*csi.Topology{{Segments: segments}}
}

// regionAllowed reports whether a CreateVolume's accessibility requirements allow this region: no
// requisite topologies, or one whose region segment is missing or equal. (Which node a node-local pool
// uses is the server's choice; the answer reports it.)
func regionAllowed(req *csi.TopologyRequirement, region string) bool {
	if req == nil || len(req.GetRequisite()) == 0 {
		return true
	}
	for _, t := range req.GetRequisite() {
		r, ok := t.GetSegments()[naming.TopologyRegion]
		if !ok || r == region {
			return true
		}
	}
	return false
}
