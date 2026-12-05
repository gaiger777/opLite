package csi

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/wrapperspb"
	mount "k8s.io/mount-utils"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// DefaultMaxVolumesPerNode is the LUNs a node VM's virtio-scsi controller takes for PVs (design §18
// question 2).
const DefaultMaxVolumesPerNode = 32

// NodeConfig configures the node plugin. It comes from flags: the node plugin holds no Orbivisor
// credentials (design §13) and never calls the API.
type NodeConfig struct {
	// Region is the topology region — the Orbivisor cluster name, the controller's region.
	Region string
	// MaxVolumesPerNode is NodeGetInfo's attach limit.
	MaxVolumesPerNode int64
	// HostTopology is the Orbivisor node the VM is pinned to, reported as the node topology key
	// for node-local pools (design §8.3); "" reports the region only.
	HostTopology string
}

// Node serves the identity and node services on a node VM: it finds the disk the controller
// attached (by WWN or serial), formats and mounts it, bind-mounts it into pods, grows its file
// system and reports its usage and health.
type Node struct {
	csi.UnimplementedIdentityServer
	csi.UnimplementedNodeServer

	cfg     NodeConfig
	version string
	devices Devices
	dmi     DMI
	mounter Mounter

	mu   sync.Mutex
	busy map[string]bool
}

// NewNode makes the node plugin. The VM id is read now: a node that cannot tell which VM it is
// must not register.
func NewNode(cfg NodeConfig, version string, devices Devices, dmi DMI, mounter Mounter) (*Node, error) {
	if cfg.Region == "" {
		return nil, errors.New("the region is required (the Orbivisor cluster name — the controller's topology region)")
	}
	if cfg.MaxVolumesPerNode < 0 {
		return nil, fmt.Errorf("max volumes per node %d is negative", cfg.MaxVolumesPerNode)
	}
	if _, err := dmi.ProductUUID(); err != nil {
		return nil, err
	}
	return &Node{cfg: cfg, version: version, devices: devices, dmi: dmi, mounter: mounter, busy: map[string]bool{}}, nil
}

// Register adds the identity and node services to a gRPC server.
func (n *Node) Register(s *grpc.Server) {
	csi.RegisterIdentityServer(s, n)
	csi.RegisterNodeServer(s, n)
}

// GetPluginInfo names the driver and its version.
func (n *Node) GetPluginInfo(context.Context, *csi.GetPluginInfoRequest) (*csi.GetPluginInfoResponse, error) {
	return &csi.GetPluginInfoResponse{Name: naming.DriverName, VendorVersion: n.version}, nil
}

// GetPluginCapabilities is the driver's (the controller's too).
func (n *Node) GetPluginCapabilities(context.Context, *csi.GetPluginCapabilitiesRequest) (*csi.GetPluginCapabilitiesResponse, error) {
	return pluginCapabilities(), nil
}

// Probe: the node plugin needs nothing but its own process.
func (n *Node) Probe(context.Context, *csi.ProbeRequest) (*csi.ProbeResponse, error) {
	return &csi.ProbeResponse{Ready: wrapperspb.Bool(true)}, nil
}

// NodeGetInfo: the node id is the VM id (DMI product_uuid), the topology the region (and the pinned
// Orbivisor node when configured).
func (n *Node) NodeGetInfo(context.Context, *csi.NodeGetInfoRequest) (*csi.NodeGetInfoResponse, error) {
	id, err := n.dmi.ProductUUID()
	if err != nil {
		return nil, status.Error(codes.FailedPrecondition, err.Error())
	}
	segments := map[string]string{naming.TopologyRegion: n.cfg.Region}
	if n.cfg.HostTopology != "" {
		segments[naming.TopologyNode] = n.cfg.HostTopology
	}
	return &csi.NodeGetInfoResponse{
		NodeId:             id,
		MaxVolumesPerNode:  n.cfg.MaxVolumesPerNode,
		AccessibleTopology: &csi.Topology{Segments: segments},
	}, nil
}

// NodeGetCapabilities: stage/unstage, stats, expansion, single-node access modes, volume health.
func (n *Node) NodeGetCapabilities(context.Context, *csi.NodeGetCapabilitiesRequest) (*csi.NodeGetCapabilitiesResponse, error) {
	var caps []*csi.NodeServiceCapability
	for _, t := range []csi.NodeServiceCapability_RPC_Type{
		csi.NodeServiceCapability_RPC_STAGE_UNSTAGE_VOLUME,
		csi.NodeServiceCapability_RPC_GET_VOLUME_STATS,
		csi.NodeServiceCapability_RPC_EXPAND_VOLUME,
		csi.NodeServiceCapability_RPC_SINGLE_NODE_MULTI_WRITER,
		csi.NodeServiceCapability_RPC_GET_VOLUME_HEALTH,
	} {
		caps = append(caps, &csi.NodeServiceCapability{Type: &csi.NodeServiceCapability_Rpc{
			Rpc: &csi.NodeServiceCapability_RPC{Type: t},
		}})
	}
	return &csi.NodeGetCapabilitiesResponse{Capabilities: caps}, nil
}

// lock keeps one operation per volume at a time; a second one is ABORTED (the CO retries).
func (n *Node) lock(volumeID string) (func(), error) {
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.busy[volumeID] {
		return nil, status.Errorf(codes.Aborted, "an operation on volume %s is in progress", volumeID)
	}
	n.busy[volumeID] = true
	return func() {
		n.mu.Lock()
		delete(n.busy, volumeID)
		n.mu.Unlock()
	}, nil
}

// find waits for the attached disk: NOT_FOUND when it does not appear, FAILED_PRECONDITION when the
// device under its name is another disk.
func (n *Node) find(ctx context.Context, d Disk) (string, error) {
	dev, err := n.devices.Find(ctx, d)
	switch {
	case errors.Is(err, errNoDevice):
		return "", status.Error(codes.NotFound, err.Error())
	case errors.Is(err, errWrongDevice):
		return "", status.Error(codes.FailedPrecondition, err.Error())
	case err != nil:
		return "", status.Errorf(codes.Internal, "finding the disk: %v", err)
	}
	return dev, nil
}

// mountedDevice is the device mounted at path, or "" when nothing is (a missing path included).
func (n *Node) mountedDevice(path string) (string, error) {
	notMnt, err := n.mounter.IsLikelyNotMountPoint(path)
	if errors.Is(err, os.ErrNotExist) {
		return "", nil
	}
	if err != nil {
		return "", status.Errorf(codes.Internal, "checking %s: %v", path, err)
	}
	if notMnt {
		return "", nil
	}
	dev, _, err := mount.GetDeviceNameFromMount(n.mounter, path)
	if err != nil {
		return "", status.Errorf(codes.Internal, "reading the mounts: %v", err)
	}
	return dev, nil
}

// volumeFSType is the file system of a mount volume: the capability's, else the StorageClass's
// (volume context), else ext4.
func volumeFSType(c *csi.VolumeCapability, volumeContext map[string]string) (string, error) {
	fs := c.GetMount().GetFsType()
	if fs == "" {
		fs = volumeContext[contextFSType]
	}
	if fs == "" {
		fs = "ext4"
	}
	if fs != "ext4" && fs != "xfs" {
		return "", invalid("file system %q (use ext4 or xfs)", fs)
	}
	return fs, nil
}

// checkNodeRequest checks the fields stage and publish share.
func checkNodeRequest(volumeID, path, pathName string, c *csi.VolumeCapability) error {
	switch {
	case volumeID == "":
		return invalid("volume_id is required")
	case path == "":
		return invalid("%s is required", pathName)
	case c == nil:
		return invalid("volume_capability is required")
	}
	if why := supportedCapability(c); why != "" {
		return invalid("unsupported volume capability: %s", why)
	}
	return nil
}

// NodeStageVolume waits for the attached disk and, for a mount volume, mounts it on the staging
// path — making the file system first only on an empty disk. A block volume needs no staging (it
// is published from the device).
func (n *Node) NodeStageVolume(ctx context.Context, req *csi.NodeStageVolumeRequest) (*csi.NodeStageVolumeResponse, error) {
	staging := req.GetStagingTargetPath()
	if err := checkNodeRequest(req.GetVolumeId(), staging, "staging_target_path", req.GetVolumeCapability()); err != nil {
		return nil, err
	}
	disk, err := diskFromContext(req.GetPublishContext())
	if err != nil {
		return nil, invalid("%v", err)
	}
	fsType := ""
	if !isBlock(req.GetVolumeCapability()) {
		if fsType, err = volumeFSType(req.GetVolumeCapability(), req.GetVolumeContext()); err != nil {
			return nil, err
		}
	}
	unlock, err := n.lock(req.GetVolumeId())
	if err != nil {
		return nil, err
	}
	defer unlock()
	dev, err := n.find(ctx, disk)
	if err != nil {
		return nil, err
	}
	if fsType == "" {
		return &csi.NodeStageVolumeResponse{}, nil
	}
	mounted, err := n.mountedDevice(staging)
	if err != nil {
		return nil, err
	}
	if mounted != "" {
		if mounted != dev {
			return nil, status.Errorf(codes.FailedPrecondition, "%s holds %s, not the volume's disk %s", staging, mounted, dev)
		}
		return &csi.NodeStageVolumeResponse{}, nil
	}
	if err := os.MkdirAll(staging, 0o750); err != nil {
		return nil, status.Errorf(codes.Internal, "%v", err)
	}
	if err := n.mounter.FormatAndMount(dev, staging, fsType, req.GetVolumeCapability().GetMount().GetMountFlags()); err != nil {
		return nil, status.Errorf(codes.Internal, "mounting %s (%s) on %s: %v", dev, fsType, staging, err)
	}
	return &csi.NodeStageVolumeResponse{}, nil
}

// NodeUnstageVolume unmounts the staging path and removes it; nothing there is success.
func (n *Node) NodeUnstageVolume(_ context.Context, req *csi.NodeUnstageVolumeRequest) (*csi.NodeUnstageVolumeResponse, error) {
	switch {
	case req.GetVolumeId() == "":
		return nil, invalid("volume_id is required")
	case req.GetStagingTargetPath() == "":
		return nil, invalid("staging_target_path is required")
	}
	unlock, err := n.lock(req.GetVolumeId())
	if err != nil {
		return nil, err
	}
	defer unlock()
	if err := mount.CleanupMountPoint(req.GetStagingTargetPath(), n.mounter, true); err != nil {
		return nil, status.Errorf(codes.Internal, "unmounting %s: %v", req.GetStagingTargetPath(), err)
	}
	return &csi.NodeUnstageVolumeResponse{}, nil
}

// NodePublishVolume bind-mounts the staged file system on the pod's target directory, or the disk's
// device on the target file of a block volume (read-only when asked).
func (n *Node) NodePublishVolume(ctx context.Context, req *csi.NodePublishVolumeRequest) (*csi.NodePublishVolumeResponse, error) {
	target, c := req.GetTargetPath(), req.GetVolumeCapability()
	if err := checkNodeRequest(req.GetVolumeId(), target, "target_path", c); err != nil {
		return nil, err
	}
	if req.GetStagingTargetPath() == "" {
		return nil, invalid("staging_target_path is required (the volume is staged first)")
	}
	unlock, err := n.lock(req.GetVolumeId())
	if err != nil {
		return nil, err
	}
	defer unlock()
	options := []string{"bind"}
	if req.GetReadonly() {
		options = append(options, "ro")
	}
	if isBlock(c) {
		return n.publishBlock(ctx, req, options)
	}
	staging := req.GetStagingTargetPath()
	staged, err := n.mountedDevice(staging)
	if err != nil {
		return nil, err
	}
	if staged == "" {
		return nil, status.Errorf(codes.FailedPrecondition, "volume %s is not staged at %s", req.GetVolumeId(), staging)
	}
	if c.GetAccessMode().GetMode() == csi.VolumeCapability_AccessMode_SINGLE_NODE_SINGLE_WRITER {
		if err := n.checkSingleWriter(staging, target); err != nil {
			return nil, err
		}
	}
	if dev, err := n.mountedDevice(target); err != nil {
		return nil, err
	} else if dev != "" {
		return &csi.NodePublishVolumeResponse{}, nil
	}
	if err := os.MkdirAll(target, 0o750); err != nil {
		return nil, status.Errorf(codes.Internal, "%v", err)
	}
	options = append(options, c.GetMount().GetMountFlags()...)
	if err := n.mounter.Mount(staging, target, "", options); err != nil {
		return nil, status.Errorf(codes.Internal, "bind-mounting %s on %s: %v", staging, target, err)
	}
	return &csi.NodePublishVolumeResponse{}, nil
}

func (n *Node) publishBlock(ctx context.Context, req *csi.NodePublishVolumeRequest, options []string) (*csi.NodePublishVolumeResponse, error) {
	disk, err := diskFromContext(req.GetPublishContext())
	if err != nil {
		return nil, invalid("%v", err)
	}
	dev, err := n.find(ctx, disk)
	if err != nil {
		return nil, err
	}
	target := req.GetTargetPath()
	if mounted, err := n.mountedDevice(target); err != nil {
		return nil, err
	} else if mounted != "" {
		return &csi.NodePublishVolumeResponse{}, nil
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o750); err != nil {
		return nil, status.Errorf(codes.Internal, "%v", err)
	}
	f, err := os.OpenFile(target, os.O_CREATE|os.O_RDONLY, 0o640)
	if err != nil {
		return nil, status.Errorf(codes.Internal, "%v", err)
	}
	_ = f.Close()
	if err := n.mounter.Mount(dev, target, "", options); err != nil {
		return nil, status.Errorf(codes.Internal, "bind-mounting %s on %s: %v", dev, target, err)
	}
	return &csi.NodePublishVolumeResponse{}, nil
}

// checkSingleWriter refuses a SINGLE_NODE_SINGLE_WRITER volume already published at another target.
func (n *Node) checkSingleWriter(staging, target string) error {
	refs, err := n.mounter.GetMountRefs(staging)
	if err != nil {
		return status.Errorf(codes.Internal, "reading the mounts of %s: %v", staging, err)
	}
	want := resolvedPath(target)
	for _, r := range refs {
		if r != want {
			return status.Errorf(codes.FailedPrecondition, "the single-writer volume is already published at %s", r)
		}
	}
	return nil
}

// resolvedPath is path with symbolic links resolved — of its directory when path does not exist yet.
func resolvedPath(path string) string {
	if p, err := filepath.EvalSymlinks(path); err == nil {
		return p
	}
	if dir, err := filepath.EvalSymlinks(filepath.Dir(path)); err == nil {
		return filepath.Join(dir, filepath.Base(path))
	}
	return path
}

// NodeUnpublishVolume unmounts the target and removes it; nothing there is success.
func (n *Node) NodeUnpublishVolume(_ context.Context, req *csi.NodeUnpublishVolumeRequest) (*csi.NodeUnpublishVolumeResponse, error) {
	switch {
	case req.GetVolumeId() == "":
		return nil, invalid("volume_id is required")
	case req.GetTargetPath() == "":
		return nil, invalid("target_path is required")
	}
	unlock, err := n.lock(req.GetVolumeId())
	if err != nil {
		return nil, err
	}
	defer unlock()
	if err := mount.CleanupMountPoint(req.GetTargetPath(), n.mounter, true); err != nil {
		return nil, status.Errorf(codes.Internal, "unmounting %s: %v", req.GetTargetPath(), err)
	}
	return &csi.NodeUnpublishVolumeResponse{}, nil
}

// statPath is NOT_FOUND for a volume path that does not exist.
func statPath(volumeID, path string) (os.FileInfo, error) {
	fi, err := os.Stat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, status.Errorf(codes.NotFound, "volume %s is not at %s", volumeID, path)
	}
	if err != nil {
		return nil, status.Errorf(codes.Internal, "%v", err)
	}
	return fi, nil
}

// NodeExpandVolume grows the file system to the disk's new size (resize2fs, xfs_growfs) after a
// SCSI capacity rescan; a block volume only gets the rescan.
func (n *Node) NodeExpandVolume(_ context.Context, req *csi.NodeExpandVolumeRequest) (*csi.NodeExpandVolumeResponse, error) {
	switch {
	case req.GetVolumeId() == "":
		return nil, invalid("volume_id is required")
	case req.GetVolumePath() == "":
		return nil, invalid("volume_path is required")
	}
	fi, err := statPath(req.GetVolumeId(), req.GetVolumePath())
	if err != nil {
		return nil, err
	}
	unlock, err := n.lock(req.GetVolumeId())
	if err != nil {
		return nil, err
	}
	defer unlock()
	if isBlock(req.GetVolumeCapability()) || !fi.IsDir() {
		var size int64
		if disk, ok := diskOfVolume(req.GetVolumeId()); ok {
			if dev, _ := n.devices.Lookup(disk); dev != "" {
				if err := n.devices.Rescan(dev); err != nil {
					return nil, status.Errorf(codes.Internal, "rescanning %s: %v", dev, err)
				}
				size, _ = deviceSize(dev)
			}
		}
		return &csi.NodeExpandVolumeResponse{CapacityBytes: size}, nil
	}
	dev, err := n.mountedDevice(req.GetVolumePath())
	if err != nil {
		return nil, err
	}
	if dev == "" {
		return nil, status.Errorf(codes.NotFound, "volume %s is not mounted at %s", req.GetVolumeId(), req.GetVolumePath())
	}
	if err := n.devices.Rescan(dev); err != nil {
		return nil, status.Errorf(codes.Internal, "rescanning %s: %v", dev, err)
	}
	if err := n.mounter.Resize(dev, req.GetVolumePath()); err != nil {
		return nil, status.Errorf(codes.Internal, "growing the file system of %s: %v", dev, err)
	}
	size, _ := deviceSize(dev)
	return &csi.NodeExpandVolumeResponse{CapacityBytes: size}, nil
}

// NodeGetVolumeStats: a mount volume's bytes and inodes (statfs), a block volume's size.
func (n *Node) NodeGetVolumeStats(_ context.Context, req *csi.NodeGetVolumeStatsRequest) (*csi.NodeGetVolumeStatsResponse, error) {
	switch {
	case req.GetVolumeId() == "":
		return nil, invalid("volume_id is required")
	case req.GetVolumePath() == "":
		return nil, invalid("volume_path is required")
	}
	fi, err := statPath(req.GetVolumeId(), req.GetVolumePath())
	if err != nil {
		return nil, err
	}
	if !fi.IsDir() {
		size, err := deviceSize(req.GetVolumePath())
		if err != nil {
			return nil, status.Errorf(codes.Internal, "%v", err)
		}
		return &csi.NodeGetVolumeStatsResponse{Usage: []*csi.VolumeUsage{{Total: size, Unit: csi.VolumeUsage_BYTES}}}, nil
	}
	if dev, err := n.mountedDevice(req.GetVolumePath()); err != nil {
		return nil, err
	} else if dev == "" {
		return nil, status.Errorf(codes.NotFound, "volume %s is not mounted at %s", req.GetVolumeId(), req.GetVolumePath())
	}
	s, err := fsStats(req.GetVolumePath())
	if err != nil {
		return nil, status.Errorf(codes.Internal, "statfs %s: %v", req.GetVolumePath(), err)
	}
	return &csi.NodeGetVolumeStatsResponse{Usage: []*csi.VolumeUsage{
		{Unit: csi.VolumeUsage_BYTES, Total: s.TotalBytes, Available: s.AvailableBytes, Used: s.UsedBytes},
		{Unit: csi.VolumeUsage_INODES, Total: s.TotalInodes, Available: s.FreeInodes, Used: s.UsedInodes},
	}}, nil
}

// NodeGetVolumeHealth reports a volume INACCESSIBLE when its disk is gone from the VM (or another
// device holds its name) or its path is not mounted — the "abnormal" of design §8.4 (CSI 1.13
// replaced NodeGetVolumeStats' volume condition with this RPC).
func (n *Node) NodeGetVolumeHealth(_ context.Context, req *csi.NodeGetVolumeHealthRequest) (*csi.NodeGetVolumeHealthResponse, error) {
	id := req.GetVolumeId()
	if id == "" {
		return nil, invalid("volume_id is required")
	}
	disk, ok := diskOfVolume(id)
	if !ok {
		return nil, status.Errorf(codes.NotFound, "volume %s is not an Orbivisor volume id", id)
	}
	// A publish directory must be a mount (a block volume's publish path is a file, its staging
	// directory holds no mount).
	mustMount := ""
	for _, p := range []string{req.GetVolumePublishPath(), req.GetStagingTargetPath()} {
		if p == "" {
			continue
		}
		fi, err := statPath(id, p)
		if err != nil {
			return nil, err
		}
		if p == req.GetVolumePublishPath() && fi.IsDir() {
			mustMount = p
		}
	}
	health := &csi.VolumeHealth{VolumeId: id}
	inaccessible := func(reason, format string, a ...any) *csi.NodeGetVolumeHealthResponse {
		health.HealthStatuses = []*csi.VolumeHealth_VolumeHealthEntry{{
			Status: csi.VolumeHealthErrorType_INACCESSIBLE, Reason: reason, Message: fmt.Sprintf(format, a...),
		}}
		return &csi.NodeGetVolumeHealthResponse{VolumeHealth: health}
	}
	dev, err := n.devices.Lookup(disk)
	switch {
	case err != nil:
		return inaccessible("WrongDevice", "%v", err), nil
	case dev == "":
		return inaccessible("DiskMissing", "the disk (%s) is not attached to this VM", disk), nil
	}
	if mustMount != "" {
		if got, err := n.mountedDevice(mustMount); err != nil {
			return nil, err
		} else if got == "" {
			return inaccessible("NotMounted", "nothing is mounted at %s", mustMount), nil
		}
	}
	return &csi.NodeGetVolumeHealthResponse{VolumeHealth: health}, nil
}
