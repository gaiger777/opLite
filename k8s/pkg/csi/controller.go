package csi

import (
	"context"
	"fmt"
	"time"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/timestamppb"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Sizes: volumes are made in whole GiB (design §8.2) — or, when a limit does not allow that, in
// 512-byte steps (the server's unit).
const (
	GiB        = int64(1) << 30
	sectorSize = int64(512)
)

func invalid(format string, a ...any) error {
	return status.Errorf(codes.InvalidArgument, format, a...)
}

// volumeSize is the size to make for a capacity range: the larger of required and min (1 GiB — or
// the limit when that is smaller — when both are 0), rounded up to GiB — or to 512 bytes when the GiB size passes the limit. Out of range
// when even that passes the limit.
func volumeSize(r *csi.CapacityRange, min int64) (int64, error) {
	required, limit := r.GetRequiredBytes(), r.GetLimitBytes()
	if required < 0 || limit < 0 {
		return 0, invalid("capacity_range must not be negative")
	}
	if limit > 0 && required > limit {
		return 0, status.Errorf(codes.OutOfRange, "required_bytes %d is above limit_bytes %d", required, limit)
	}
	base := max(required, min)
	if base == 0 {
		base = GiB
		if limit > 0 && limit < GiB { // no size asked: the largest the limit allows
			base = max(limit/sectorSize*sectorSize, sectorSize)
		}
	}
	size := roundUp(base, GiB)
	if limit > 0 && size > limit {
		size = roundUp(base, sectorSize)
	}
	if limit > 0 && size > limit {
		return 0, status.Errorf(codes.OutOfRange, "no size of 512-byte sectors between %d and %d bytes", base, limit)
	}
	return size, nil
}

func roundUp(n, unit int64) int64 { return (n + unit - 1) / unit * unit }

// supportedCapability reports why a volume capability is not supported ("" = supported): block or
// mount (ext4, xfs), one node (RWO, RWOP; single-node multi-writer).
func supportedCapability(c *csi.VolumeCapability) string {
	if c == nil {
		return "empty volume capability"
	}
	switch t := c.GetAccessType().(type) {
	case *csi.VolumeCapability_Block:
	case *csi.VolumeCapability_Mount:
		if fs := t.Mount.GetFsType(); fs != "" && fs != "ext4" && fs != "xfs" {
			return fmt.Sprintf("file system %q (use ext4 or xfs)", fs)
		}
	default:
		return "access type must be block or mount"
	}
	switch c.GetAccessMode().GetMode() {
	case csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER,
		csi.VolumeCapability_AccessMode_SINGLE_NODE_SINGLE_WRITER,
		csi.VolumeCapability_AccessMode_SINGLE_NODE_MULTI_WRITER:
		return ""
	}
	return fmt.Sprintf("access mode %s (a volume attaches to one node)", c.GetAccessMode().GetMode())
}

func checkCapabilities(caps []*csi.VolumeCapability) error {
	if len(caps) == 0 {
		return invalid("volume_capabilities are required")
	}
	for _, c := range caps {
		if why := supportedCapability(c); why != "" {
			return invalid("unsupported volume capability: %s", why)
		}
	}
	return nil
}

func isBlock(c *csi.VolumeCapability) bool { return c.GetBlock() != nil }

// CreateVolume makes a volume in the pool of the StorageClass, idempotent by name (design §7.8): the
// container orchestrator's name (pvc-<uid>) is the Orbivisor name (shortened with a hash when it is
// not a valid one). An existing volume with that name must have the same pool, a size in the range,
// the same source and this cluster's label; else ALREADY_EXISTS.
func (d *Driver) CreateVolume(ctx context.Context, req *csi.CreateVolumeRequest) (*csi.CreateVolumeResponse, error) {
	if req.GetName() == "" {
		return nil, invalid("name is required")
	}
	if err := checkCapabilities(req.GetVolumeCapabilities()); err != nil {
		return nil, err
	}
	p, err := parseParams(req.GetParameters())
	if err != nil {
		return nil, invalid("%v", err)
	}
	if !regionAllowed(req.GetAccessibilityRequirements(), d.region) {
		return nil, status.Errorf(codes.ResourceExhausted, "the requisite topology does not include region %q", d.region)
	}
	pool, err := d.client.Pool(ctx, p.pool)
	if orbclient.IsNotFound(err) {
		return nil, invalid("storage pool %q not found", p.pool)
	}
	if err != nil {
		return nil, err
	}
	source, sourceLabel, minSize, err := d.contentSource(ctx, req.GetVolumeContentSource(), pool)
	if err != nil {
		return nil, err
	}
	size, err := volumeSize(req.GetCapacityRange(), minSize)
	if err != nil {
		return nil, err
	}
	format := p.format
	if format == "" {
		format = "qcow2"
		if pool.IsBlock() {
			format = "raw"
		}
	}
	labels := map[string]string{
		naming.ClusterLabel:   d.cfg.Cluster,
		naming.ManagedByLabel: naming.ManagedByValue,
	}
	for k, v := range p.labels {
		labels[k] = v
	}
	if sourceLabel != "" {
		labels[naming.SourceLabel] = sourceLabel
	}
	limit := req.GetCapacityRange().GetLimitBytes()
	required := max(req.GetCapacityRange().GetRequiredBytes(), minSize)
	differs := func(v *orbclient.Volume) string {
		got := int64(v.Spec.SizeBytes)
		switch {
		case v.Spec.Pool != pool.Name:
			return "pool"
		case got < required || (limit > 0 && got > limit):
			return "size"
		case v.Labels[naming.SourceLabel] != sourceLabel:
			return "content source"
		case v.Labels[naming.ClusterLabel] != d.cfg.Cluster:
			return "cluster"
		}
		return ""
	}
	v, err := d.client.CreateVolume(ctx, orbclient.CreateVolumeRequest{
		Name:   naming.Name(req.GetName()),
		Labels: labels,
		Spec:   orbclient.VolumeSpec{Pool: pool.Name, SizeBytes: uint64(size), Format: format},
		Source: source,
	}, differs)
	if err != nil {
		return nil, err
	}
	ctxVars := map[string]string{contextBus: p.bus}
	if p.fsType != "" {
		ctxVars[contextFSType] = p.fsType
	}
	return &csi.CreateVolumeResponse{Volume: &csi.Volume{
		VolumeId:           v.ID,
		CapacityBytes:      int64(v.Spec.SizeBytes),
		VolumeContext:      ctxVars,
		ContentSource:      req.GetVolumeContentSource(),
		AccessibleTopology: volumeTopology(d.region, pool, v),
	}}, nil
}

// contentSource checks a CreateVolume source: the snapshot or volume must exist (NOT_FOUND) and be in
// the same pool (INVALID_ARGUMENT — copies stay in their pool). It returns the API source, the source
// label and the source's size (the new volume is at least that big).
func (d *Driver) contentSource(ctx context.Context, src *csi.VolumeContentSource, pool *orbclient.Pool) (*orbclient.VolumeSource, string, int64, error) {
	if src == nil {
		return nil, "", 0, nil
	}
	var (
		volumeKey string
		out       orbclient.VolumeSource
		label     string
		size      int64
	)
	switch {
	case src.GetSnapshot() != nil:
		id := src.GetSnapshot().GetSnapshotId()
		if id == "" {
			return nil, "", 0, invalid("volume_content_source.snapshot.snapshot_id is required")
		}
		s, err := d.client.Snapshot(ctx, id)
		if orbclient.IsNotFound(err) {
			return nil, "", 0, status.Errorf(codes.NotFound, "snapshot %s not found", id)
		}
		if err != nil {
			return nil, "", 0, err
		}
		if s.Status.State != orbclient.SnapshotReady {
			return nil, "", 0, status.Errorf(codes.FailedPrecondition, "snapshot %s is %s", id, s.Status.State)
		}
		volumeKey, out.Snapshot, label = s.Spec.Volume, s.ID, "snapshot/"+s.ID
		if s.Status.SizeBytes != nil {
			size = int64(*s.Status.SizeBytes)
		}
	case src.GetVolume() != nil:
		id := src.GetVolume().GetVolumeId()
		if id == "" {
			return nil, "", 0, invalid("volume_content_source.volume.volume_id is required")
		}
		volumeKey, out.Volume, label = id, id, "volume/"+id
	default:
		return nil, "", 0, invalid("unknown volume_content_source")
	}
	v, err := d.client.Volume(ctx, volumeKey)
	if orbclient.IsNotFound(err) {
		return nil, "", 0, status.Errorf(codes.NotFound, "source volume %s not found", volumeKey)
	}
	if err != nil {
		return nil, "", 0, err
	}
	if v.Spec.Pool != pool.Name {
		return nil, "", 0, invalid("the source is in pool %q, not %q (copies stay in their pool)", v.Spec.Pool, pool.Name)
	}
	if size == 0 {
		size = int64(v.Spec.SizeBytes)
	}
	return &out, label, size, nil
}

// DeleteVolume deletes a volume: a missing one is done; outside the token's fence PERMISSION_DENIED;
// attached or with snapshots FAILED_PRECONDITION (the server's 403/409 codes).
func (d *Driver) DeleteVolume(ctx context.Context, req *csi.DeleteVolumeRequest) (*csi.DeleteVolumeResponse, error) {
	if req.GetVolumeId() == "" {
		return nil, invalid("volume_id is required")
	}
	if err := d.client.DeleteVolume(ctx, req.GetVolumeId()); err != nil {
		return nil, err
	}
	return &csi.DeleteVolumeResponse{}, nil
}

// ControllerPublishVolume attaches the volume to the node VM (POST /vms/{node}/disks — idempotent)
// and hands the node plugin how to find the disk: publish_context {wwn, serial, bus}.
func (d *Driver) ControllerPublishVolume(ctx context.Context, req *csi.ControllerPublishVolumeRequest) (*csi.ControllerPublishVolumeResponse, error) {
	switch {
	case req.GetVolumeId() == "":
		return nil, invalid("volume_id is required")
	case req.GetNodeId() == "":
		return nil, invalid("node_id is required")
	case req.GetVolumeCapability() == nil:
		return nil, invalid("volume_capability is required")
	}
	if why := supportedCapability(req.GetVolumeCapability()); why != "" {
		return nil, invalid("unsupported volume capability: %s", why)
	}
	v, err := d.client.Volume(ctx, req.GetVolumeId())
	if orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "volume %s not found", req.GetVolumeId())
	}
	if err != nil {
		return nil, err
	}
	vm, err := d.client.VM(ctx, req.GetNodeId())
	if orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "node %s (an Orbivisor VM) not found", req.GetNodeId())
	}
	if err != nil {
		return nil, err
	}
	bus := req.GetVolumeContext()[contextBus]
	if bus == "" {
		bus = BusSCSI
	}
	for _, disk := range vm.Spec.Disks {
		if disk.Volume == v.Name && (disk.ReadOnly != req.GetReadonly() || disk.Bus != bus) {
			return nil, status.Errorf(codes.AlreadyExists,
				"volume %s is attached to node %s with read_only=%v on %s", v.ID, vm.ID, disk.ReadOnly, disk.Bus)
		}
	}
	disk, err := d.client.AttachDisk(ctx, vm.ID, orbclient.AttachRequest{Volume: v.ID, Bus: bus, ReadOnly: req.GetReadonly()})
	if err != nil {
		return nil, err
	}
	return &csi.ControllerPublishVolumeResponse{PublishContext: map[string]string{
		"wwn": disk.WWN, "serial": disk.Serial, contextBus: disk.Bus,
	}}, nil
}

// ControllerUnpublishVolume detaches the volume from the node VM (a detached volume or a missing VM is
// done). Without a node id it detaches from every VM of the cluster that has it.
func (d *Driver) ControllerUnpublishVolume(ctx context.Context, req *csi.ControllerUnpublishVolumeRequest) (*csi.ControllerUnpublishVolumeResponse, error) {
	if req.GetVolumeId() == "" {
		return nil, invalid("volume_id is required")
	}
	nodes := []string{req.GetNodeId()}
	if req.GetNodeId() == "" {
		v, err := d.client.Volume(ctx, req.GetVolumeId())
		if orbclient.IsNotFound(err) {
			return &csi.ControllerUnpublishVolumeResponse{}, nil
		}
		if err != nil {
			return nil, err
		}
		users, err := d.diskUsers(ctx)
		if err != nil {
			return nil, err
		}
		nodes = users[v.Name]
	}
	for _, node := range nodes {
		if err := d.client.DetachDisk(ctx, node, req.GetVolumeId()); err != nil && !orbclient.IsNotFound(err) {
			return nil, err
		}
	}
	return &csi.ControllerUnpublishVolumeResponse{}, nil
}

// diskUsers maps volume names to the ids of this cluster's VMs that have them.
func (d *Driver) diskUsers(ctx context.Context) (map[string][]string, error) {
	vms, err := d.client.VMs(ctx, naming.ClusterSelector(d.cfg.Cluster))
	if err != nil {
		return nil, err
	}
	return orbclient.DiskUsers(vms), nil
}

// ValidateVolumeCapabilities confirms block/mount on one node.
func (d *Driver) ValidateVolumeCapabilities(ctx context.Context, req *csi.ValidateVolumeCapabilitiesRequest) (*csi.ValidateVolumeCapabilitiesResponse, error) {
	if req.GetVolumeId() == "" {
		return nil, invalid("volume_id is required")
	}
	if len(req.GetVolumeCapabilities()) == 0 {
		return nil, invalid("volume_capabilities are required")
	}
	if _, err := d.client.Volume(ctx, req.GetVolumeId()); orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "volume %s not found", req.GetVolumeId())
	} else if err != nil {
		return nil, err
	}
	for _, c := range req.GetVolumeCapabilities() {
		if why := supportedCapability(c); why != "" {
			return &csi.ValidateVolumeCapabilitiesResponse{Message: why}, nil
		}
	}
	return &csi.ValidateVolumeCapabilitiesResponse{Confirmed: &csi.ValidateVolumeCapabilitiesResponse_Confirmed{
		VolumeContext:      req.GetVolumeContext(),
		VolumeCapabilities: req.GetVolumeCapabilities(),
		Parameters:         req.GetParameters(),
	}}, nil
}

// ControllerExpandVolume grows a volume (online too); a file system then needs the node to grow it.
func (d *Driver) ControllerExpandVolume(ctx context.Context, req *csi.ControllerExpandVolumeRequest) (*csi.ControllerExpandVolumeResponse, error) {
	if req.GetVolumeId() == "" {
		return nil, invalid("volume_id is required")
	}
	if req.GetCapacityRange() == nil {
		return nil, invalid("capacity_range is required")
	}
	v, err := d.client.Volume(ctx, req.GetVolumeId())
	if orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "volume %s not found", req.GetVolumeId())
	}
	if err != nil {
		return nil, err
	}
	current := int64(v.Spec.SizeBytes)
	if limit := req.GetCapacityRange().GetLimitBytes(); limit > 0 && limit < current {
		return nil, status.Errorf(codes.OutOfRange, "limit_bytes %d is below the size %d (volumes do not shrink)", limit, current)
	}
	size, err := volumeSize(req.GetCapacityRange(), 0)
	if err != nil {
		return nil, err
	}
	if size > current {
		if err := d.client.ResizeVolume(ctx, v.ID, uint64(size)); err != nil {
			return nil, err
		}
	} else {
		size = current
	}
	return &csi.ControllerExpandVolumeResponse{
		CapacityBytes:         size,
		NodeExpansionRequired: !isBlock(req.GetVolumeCapability()),
	}, nil
}

// CreateSnapshot snapshots a volume, idempotent by name; the same name on another volume is
// ALREADY_EXISTS. Snapshots are crash-consistent.
func (d *Driver) CreateSnapshot(ctx context.Context, req *csi.CreateSnapshotRequest) (*csi.CreateSnapshotResponse, error) {
	if req.GetName() == "" {
		return nil, invalid("name is required")
	}
	if req.GetSourceVolumeId() == "" {
		return nil, invalid("source_volume_id is required")
	}
	v, err := d.client.Volume(ctx, req.GetSourceVolumeId())
	if orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "volume %s not found", req.GetSourceVolumeId())
	}
	if err != nil {
		return nil, err
	}
	s, err := d.client.CreateSnapshot(ctx, orbclient.CreateSnapshotRequest{
		Name:   naming.Name(req.GetName()),
		Volume: v.ID,
		Labels: map[string]string{naming.ClusterLabel: d.cfg.Cluster, naming.ManagedByLabel: naming.ManagedByValue},
	}, v.ID)
	if err != nil {
		return nil, err
	}
	return &csi.CreateSnapshotResponse{Snapshot: snapshotInfo(s, int64(v.Spec.SizeBytes))}, nil
}

func snapshotInfo(s *orbclient.VolumeSnapshot, fallbackSize int64) *csi.Snapshot {
	out := &csi.Snapshot{
		SnapshotId:     s.ID,
		SourceVolumeId: s.Spec.Volume,
		SizeBytes:      fallbackSize,
		ReadyToUse:     s.Status.State == orbclient.SnapshotReady,
	}
	if s.Status.SizeBytes != nil {
		out.SizeBytes = int64(*s.Status.SizeBytes)
	}
	if s.Status.CreatedAt != nil {
		out.CreationTime = timestamppb.New(unix(*s.Status.CreatedAt))
	}
	return out
}

// DeleteSnapshot deletes a snapshot (a missing one is done).
func (d *Driver) DeleteSnapshot(ctx context.Context, req *csi.DeleteSnapshotRequest) (*csi.DeleteSnapshotResponse, error) {
	if req.GetSnapshotId() == "" {
		return nil, invalid("snapshot_id is required")
	}
	if err := d.client.DeleteSnapshot(ctx, req.GetSnapshotId()); err != nil {
		return nil, err
	}
	return &csi.DeleteSnapshotResponse{}, nil
}

// ListSnapshots lists this cluster's snapshots (by label), optionally one snapshot or the snapshots of
// one volume, in pages.
func (d *Driver) ListSnapshots(ctx context.Context, req *csi.ListSnapshotsRequest) (*csi.ListSnapshotsResponse, error) {
	if req.GetMaxEntries() < 0 {
		return nil, invalid("max_entries must not be negative")
	}
	list, err := d.client.Snapshots(ctx, naming.ClusterSelector(d.cfg.Cluster))
	if err != nil {
		return nil, err
	}
	var keep []orbclient.VolumeSnapshot
	for _, s := range list {
		if (req.GetSnapshotId() == "" || s.ID == req.GetSnapshotId()) &&
			(req.GetSourceVolumeId() == "" || s.Spec.Volume == req.GetSourceVolumeId()) {
			keep = append(keep, s)
		}
	}
	id := func(s orbclient.VolumeSnapshot) string { return s.ID }
	orbclient.SortByID(keep, id)
	page, next, err := orbclient.Page(keep, id, req.GetStartingToken(), int(req.GetMaxEntries()))
	if err != nil {
		return nil, status.Errorf(codes.Aborted, "starting_token %q: %v", req.GetStartingToken(), err)
	}
	out := &csi.ListSnapshotsResponse{NextToken: next}
	for i := range page {
		out.Entries = append(out.Entries, &csi.ListSnapshotsResponse_Entry{Snapshot: snapshotInfo(&page[i], 0)})
	}
	return out, nil
}

// ListVolumes lists this cluster's volumes (by label) in pages, with the VMs they are attached to.
func (d *Driver) ListVolumes(ctx context.Context, req *csi.ListVolumesRequest) (*csi.ListVolumesResponse, error) {
	if req.GetMaxEntries() < 0 {
		return nil, invalid("max_entries must not be negative")
	}
	list, err := d.client.Volumes(ctx, naming.ClusterSelector(d.cfg.Cluster))
	if err != nil {
		return nil, err
	}
	id := func(v orbclient.Volume) string { return v.ID }
	orbclient.SortByID(list, id)
	page, next, err := orbclient.Page(list, id, req.GetStartingToken(), int(req.GetMaxEntries()))
	if err != nil {
		return nil, status.Errorf(codes.Aborted, "starting_token %q: %v", req.GetStartingToken(), err)
	}
	users, err := d.diskUsers(ctx)
	if err != nil {
		return nil, err
	}
	out := &csi.ListVolumesResponse{NextToken: next}
	for _, v := range page {
		out.Entries = append(out.Entries, &csi.ListVolumesResponse_Entry{
			Volume: &csi.Volume{VolumeId: v.ID, CapacityBytes: int64(v.Spec.SizeBytes)},
			Status: &csi.ListVolumesResponse_VolumeStatus{PublishedNodeIds: users[v.Name]},
		})
	}
	return out, nil
}

// ControllerGetVolume is one volume with the VMs it is attached to.
func (d *Driver) ControllerGetVolume(ctx context.Context, req *csi.ControllerGetVolumeRequest) (*csi.ControllerGetVolumeResponse, error) {
	if req.GetVolumeId() == "" {
		return nil, invalid("volume_id is required")
	}
	v, err := d.client.Volume(ctx, req.GetVolumeId())
	if orbclient.IsNotFound(err) {
		return nil, status.Errorf(codes.NotFound, "volume %s not found", req.GetVolumeId())
	}
	if err != nil {
		return nil, err
	}
	users, err := d.diskUsers(ctx)
	if err != nil {
		return nil, err
	}
	return &csi.ControllerGetVolumeResponse{
		Volume: &csi.Volume{VolumeId: v.ID, CapacityBytes: int64(v.Spec.SizeBytes)},
		Status: &csi.ControllerGetVolumeResponse_VolumeStatus{PublishedNodeIds: users[v.Name]},
	}, nil
}

// GetCapacity is the free space of the StorageClass pool (a node-local pool's whole free space —
// approximate, design §16). Without a pool parameter it is 0.
func (d *Driver) GetCapacity(ctx context.Context, req *csi.GetCapacityRequest) (*csi.GetCapacityResponse, error) {
	name := req.GetParameters()[ParamPool]
	if name == "" {
		return &csi.GetCapacityResponse{}, nil
	}
	pool, err := d.client.Pool(ctx, name)
	if orbclient.IsNotFound(err) {
		return nil, invalid("storage pool %q not found", name)
	}
	if err != nil {
		return nil, err
	}
	var available int64
	if pool.Status.AvailableBytes != nil {
		available = int64(*pool.Status.AvailableBytes)
	}
	return &csi.GetCapacityResponse{AvailableCapacity: available}, nil
}

// ControllerGetCapabilities is design §8.2's list.
func (d *Driver) ControllerGetCapabilities(context.Context, *csi.ControllerGetCapabilitiesRequest) (*csi.ControllerGetCapabilitiesResponse, error) {
	var caps []*csi.ControllerServiceCapability
	for _, t := range controllerCapabilities {
		caps = append(caps, &csi.ControllerServiceCapability{Type: &csi.ControllerServiceCapability_Rpc{
			Rpc: &csi.ControllerServiceCapability_RPC{Type: t},
		}})
	}
	return &csi.ControllerGetCapabilitiesResponse{Capabilities: caps}, nil
}

var controllerCapabilities = []csi.ControllerServiceCapability_RPC_Type{
	csi.ControllerServiceCapability_RPC_CREATE_DELETE_VOLUME,
	csi.ControllerServiceCapability_RPC_PUBLISH_UNPUBLISH_VOLUME,
	csi.ControllerServiceCapability_RPC_PUBLISH_READONLY,
	csi.ControllerServiceCapability_RPC_EXPAND_VOLUME,
	csi.ControllerServiceCapability_RPC_CREATE_DELETE_SNAPSHOT,
	csi.ControllerServiceCapability_RPC_LIST_SNAPSHOTS,
	csi.ControllerServiceCapability_RPC_CLONE_VOLUME,
	csi.ControllerServiceCapability_RPC_LIST_VOLUMES,
	csi.ControllerServiceCapability_RPC_LIST_VOLUMES_PUBLISHED_NODES,
	csi.ControllerServiceCapability_RPC_GET_CAPACITY,
	csi.ControllerServiceCapability_RPC_GET_VOLUME,
	csi.ControllerServiceCapability_RPC_SINGLE_NODE_MULTI_WRITER,
}

// unix is a time from Unix seconds.
func unix(secs int64) time.Time { return time.Unix(secs, 0) }
