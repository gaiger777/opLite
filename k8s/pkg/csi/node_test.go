package csi

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"sync"
	"testing"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	mount "k8s.io/mount-utils"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// fakeDMI is a node VM's id.
type fakeDMI string

func (f fakeDMI) ProductUUID() (string, error) {
	if f == "" {
		return "", errors.New("no product_uuid")
	}
	return string(f), nil
}

// fakeDevices attaches a disk the moment it is looked for: a file named by its by-id link in dir
// (the devserver attaches nothing a guest could see).
type fakeDevices struct {
	dir string

	mu      sync.Mutex
	rescans []string
}

func (f *fakeDevices) Find(_ context.Context, d Disk) (string, error) {
	links := d.links()
	if len(links) == 0 {
		return "", errNoDevice
	}
	if dev, err := f.Lookup(d); dev != "" || err != nil {
		return dev, err
	}
	p := filepath.Join(f.dir, links[0])
	if err := os.WriteFile(p, nil, 0o600); err != nil {
		return "", err
	}
	return p, nil
}

func (f *fakeDevices) Lookup(d Disk) (string, error) {
	for _, l := range d.links() {
		p := filepath.Join(f.dir, l)
		if _, err := os.Stat(p); err == nil {
			return p, nil
		}
	}
	return "", nil
}

func (f *fakeDevices) Rescan(device string) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.rescans = append(f.rescans, device)
	return nil
}

// fakeMounter is mount-utils' FakeMounter (mounts in memory, real directories) plus a record of
// the file systems made and grown.
type fakeMounter struct {
	*mount.FakeMounter

	mu        sync.Mutex
	formatted map[string]string
	formats   int
	resized   []string
}

func newFakeMounter() *fakeMounter {
	return &fakeMounter{FakeMounter: mount.NewFakeMounter(nil), formatted: map[string]string{}}
}

func (m *fakeMounter) FormatAndMount(device, target, fsType string, options []string) error {
	m.mu.Lock()
	if m.formatted[device] == "" {
		m.formatted[device] = fsType
		m.formats++
	}
	m.mu.Unlock()
	return m.Mount(device, target, fsType, options)
}

func (m *fakeMounter) Resize(device, _ string) error {
	m.mu.Lock()
	defer m.mu.Unlock()
	m.resized = append(m.resized, device)
	return nil
}

func (m *fakeMounter) mountAt(t *testing.T, path string) *mount.MountPoint {
	t.Helper()
	mps, _ := m.List()
	want := resolvedPath(path)
	for i := range mps {
		if mps[i].Path == want {
			return &mps[i]
		}
	}
	return nil
}

// testNode is a node plugin on fakes, for VM vmID.
type testNode struct {
	*Node
	devices *fakeDevices
	mounter *fakeMounter
	dir     string
}

func newTestNode(t *testing.T, vmID, region string) *testNode {
	t.Helper()
	// resolved: mount-utils' FakeMounter matches a bind source by its resolved path (macOS's /var)
	dir, err := filepath.EvalSymlinks(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	devs := &fakeDevices{dir: filepath.Join(dir, "dev")}
	if err := os.Mkdir(devs.dir, 0o755); err != nil {
		t.Fatal(err)
	}
	m := newFakeMounter()
	n, err := NewNode(NodeConfig{Region: region, MaxVolumesPerNode: DefaultMaxVolumesPerNode}, "test", devs, fakeDMI(vmID), m)
	if err != nil {
		t.Fatal(err)
	}
	return &testNode{Node: n, devices: devs, mounter: m, dir: dir}
}

const testVMID = "0193a1b2-0000-7000-8000-000000000001"

func publishContext(volumeID, bus string) map[string]string {
	wwn, _ := naming.WWN(volumeID)
	serial, _ := naming.Serial(volumeID)
	return map[string]string{contextWWN: wwn, contextSerial: serial, contextBus: bus}
}

func capability(block bool, mode csi.VolumeCapability_AccessMode_Mode, fs string) *csi.VolumeCapability {
	c := &csi.VolumeCapability{AccessMode: &csi.VolumeCapability_AccessMode{Mode: mode}}
	if block {
		c.AccessType = &csi.VolumeCapability_Block{Block: &csi.VolumeCapability_BlockVolume{}}
	} else {
		c.AccessType = &csi.VolumeCapability_Mount{Mount: &csi.VolumeCapability_MountVolume{FsType: fs}}
	}
	return c
}

func code(err error) codes.Code { return status.Code(err) }

func TestNodeGetInfoAndCapabilities(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	info, err := n.NodeGetInfo(ctx, &csi.NodeGetInfoRequest{})
	if err != nil || info.NodeId != testVMID || info.MaxVolumesPerNode != 32 ||
		len(info.AccessibleTopology.Segments) != 1 || info.AccessibleTopology.Segments[naming.TopologyRegion] != "orb" {
		t.Fatalf("%v %v", info, err)
	}
	n.cfg.HostTopology = "node-id-1"
	info, _ = n.NodeGetInfo(ctx, &csi.NodeGetInfoRequest{})
	if info.AccessibleTopology.Segments[naming.TopologyNode] != "node-id-1" {
		t.Fatalf("%v", info)
	}
	caps, _ := n.NodeGetCapabilities(ctx, &csi.NodeGetCapabilitiesRequest{})
	var got []csi.NodeServiceCapability_RPC_Type
	for _, c := range caps.Capabilities {
		got = append(got, c.GetRpc().GetType())
	}
	for _, want := range []csi.NodeServiceCapability_RPC_Type{csi.NodeServiceCapability_RPC_STAGE_UNSTAGE_VOLUME,
		csi.NodeServiceCapability_RPC_GET_VOLUME_STATS, csi.NodeServiceCapability_RPC_EXPAND_VOLUME,
		csi.NodeServiceCapability_RPC_SINGLE_NODE_MULTI_WRITER, csi.NodeServiceCapability_RPC_GET_VOLUME_HEALTH} {
		if !slices.Contains(got, want) {
			t.Errorf("missing %v", want)
		}
	}
	// The plugin capabilities are the driver's, the same as the controller's.
	pc, _ := n.GetPluginCapabilities(ctx, &csi.GetPluginCapabilitiesRequest{})
	if len(pc.Capabilities) != len(pluginCapabilities().Capabilities) {
		t.Fatalf("%v", pc)
	}
	// No VM id, no region: the plugin does not start.
	if _, err := NewNode(NodeConfig{Region: "orb"}, "", n.devices, fakeDMI(""), n.mounter); err == nil {
		t.Error("started without a VM id")
	}
	if _, err := NewNode(NodeConfig{}, "", n.devices, fakeDMI(testVMID), n.mounter); err == nil {
		t.Error("started without a region")
	}
}

// A mount volume: staged once (formatted once, however often staged), bind-published read-only,
// stats and expansion on the published path, unpublish/unstage remove the paths and are idempotent.
func TestNodeMountVolumeLifecycle(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	staging, target := filepath.Join(n.dir, "staging"), filepath.Join(n.dir, "pods", "target")
	c := capability(false, csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER, "")
	pc := publishContext(testVolumeID, BusSCSI)
	for range 3 {
		_, err := n.NodeStageVolume(ctx, &csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
			VolumeCapability: c, PublishContext: pc, VolumeContext: map[string]string{contextFSType: "xfs"}})
		if err != nil {
			t.Fatal(err)
		}
	}
	dev := filepath.Join(n.devices.dir, "wwn-0x50193a1b2c3d47e5")
	if n.mounter.formats != 1 || n.mounter.formatted[dev] != "xfs" {
		t.Fatalf("formats %d %v", n.mounter.formats, n.mounter.formatted)
	}
	if mp := n.mounter.mountAt(t, staging); mp == nil || mp.Device != dev || mp.Type != "xfs" {
		t.Fatalf("staging mount %v", mp)
	}
	for range 2 {
		_, err := n.NodePublishVolume(ctx, &csi.NodePublishVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
			TargetPath: target, VolumeCapability: c, PublishContext: pc, Readonly: true})
		if err != nil {
			t.Fatal(err)
		}
	}
	mp := n.mounter.mountAt(t, target)
	if mp == nil || mp.Device != dev || !slices.Contains(mp.Opts, "bind") || !slices.Contains(mp.Opts, "ro") {
		t.Fatalf("target mount %v", mp)
	}
	if mps, _ := n.mounter.List(); len(mps) != 2 {
		t.Fatalf("mounts %v", mps)
	}
	stats, err := n.NodeGetVolumeStats(ctx, &csi.NodeGetVolumeStatsRequest{VolumeId: testVolumeID, VolumePath: target})
	if err != nil || len(stats.Usage) != 2 || stats.Usage[0].Unit != csi.VolumeUsage_BYTES || stats.Usage[0].Total <= 0 ||
		stats.Usage[1].Unit != csi.VolumeUsage_INODES {
		t.Fatalf("%v %v", stats, err)
	}
	if _, err := n.NodeExpandVolume(ctx, &csi.NodeExpandVolumeRequest{VolumeId: testVolumeID, VolumePath: target,
		VolumeCapability: c}); err != nil {
		t.Fatal(err)
	}
	if !slices.Equal(n.mounter.resized, []string{dev}) || !slices.Equal(n.devices.rescans, []string{dev}) {
		t.Fatalf("resized %v rescans %v", n.mounter.resized, n.devices.rescans)
	}
	health, err := n.NodeGetVolumeHealth(ctx, &csi.NodeGetVolumeHealthRequest{VolumeId: testVolumeID, VolumePublishPath: target})
	if err != nil || len(health.VolumeHealth.HealthStatuses) != 0 {
		t.Fatalf("%v %v", health, err)
	}
	for range 2 {
		if _, err := n.NodeUnpublishVolume(ctx, &csi.NodeUnpublishVolumeRequest{VolumeId: testVolumeID, TargetPath: target}); err != nil {
			t.Fatal(err)
		}
		if _, err := n.NodeUnstageVolume(ctx, &csi.NodeUnstageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging}); err != nil {
			t.Fatal(err)
		}
	}
	for _, p := range []string{target, staging} {
		if _, err := os.Stat(p); !errors.Is(err, os.ErrNotExist) {
			t.Errorf("%s is left: %v", p, err)
		}
	}
	if mps, _ := n.mounter.List(); len(mps) != 0 {
		t.Fatalf("mounts %v", mps)
	}
	// Staged again: the disk keeps its file system.
	if _, err := n.NodeStageVolume(ctx, &csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		VolumeCapability: c, PublishContext: pc}); err != nil || n.mounter.formats != 1 {
		t.Fatalf("%v formats %d", err, n.mounter.formats)
	}
}

// A block volume: nothing to stage, the device bind-mounted on a target file, its size as stats.
func TestNodeBlockVolume(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	staging, target := filepath.Join(n.dir, "staging"), filepath.Join(n.dir, "pods", "dev", "vol")
	c := capability(true, csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER, "")
	pc := publishContext(testVolumeID, BusVirtioBlk)
	if _, err := n.NodeStageVolume(ctx, &csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		VolumeCapability: c, PublishContext: pc}); err != nil {
		t.Fatal(err)
	}
	if mps, _ := n.mounter.List(); len(mps) != 0 || n.mounter.formats != 0 {
		t.Fatalf("staged a block volume: %v", mps)
	}
	dev := filepath.Join(n.devices.dir, "virtio-ov0193a1b2c3d47e5f8a")
	if err := os.WriteFile(dev, make([]byte, 4096), 0o600); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if _, err := n.NodePublishVolume(ctx, &csi.NodePublishVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
			TargetPath: target, VolumeCapability: c, PublishContext: pc}); err != nil {
			t.Fatal(err)
		}
	}
	if mp := n.mounter.mountAt(t, target); mp == nil || mp.Device != dev || !slices.Contains(mp.Opts, "bind") {
		t.Fatalf("%v", mp)
	}
	if fi, err := os.Stat(target); err != nil || fi.IsDir() {
		t.Fatalf("target %v %v", fi, err)
	}
	// (The fake bind mount leaves the target file empty: stats of the device itself.)
	stats, err := n.NodeGetVolumeStats(ctx, &csi.NodeGetVolumeStatsRequest{VolumeId: testVolumeID, VolumePath: dev})
	if err != nil || len(stats.Usage) != 1 || stats.Usage[0].Total != 4096 {
		t.Fatalf("%v %v", stats, err)
	}
	exp, err := n.NodeExpandVolume(ctx, &csi.NodeExpandVolumeRequest{VolumeId: testVolumeID, VolumePath: target, VolumeCapability: c})
	if err != nil || exp.CapacityBytes != 4096 || len(n.mounter.resized) != 0 || !slices.Equal(n.devices.rescans, []string{dev}) {
		t.Fatalf("%v %v resized %v rescans %v", exp, err, n.mounter.resized, n.devices.rescans)
	}
	if _, err := n.NodeUnpublishVolume(ctx, &csi.NodeUnpublishVolumeRequest{VolumeId: testVolumeID, TargetPath: target}); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(target); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("target left: %v", err)
	}
}

// A single-writer volume is published at one target; the other single-node modes at several.
func TestNodeSingleWriter(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	staging := filepath.Join(n.dir, "staging")
	pc := publishContext(testVolumeID, BusSCSI)
	snsw := capability(false, csi.VolumeCapability_AccessMode_SINGLE_NODE_SINGLE_WRITER, "ext4")
	if _, err := n.NodeStageVolume(ctx, &csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		VolumeCapability: snsw, PublishContext: pc}); err != nil {
		t.Fatal(err)
	}
	publish := func(target string, c *csi.VolumeCapability) error {
		_, err := n.NodePublishVolume(ctx, &csi.NodePublishVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
			TargetPath: filepath.Join(n.dir, target), VolumeCapability: c, PublishContext: pc})
		return err
	}
	if err := publish("a", snsw); err != nil {
		t.Fatal(err)
	}
	if err := publish("a", snsw); err != nil {
		t.Fatalf("again at the same target: %v", err)
	}
	if err := publish("b", snsw); code(err) != codes.FailedPrecondition {
		t.Fatalf("second target: %v", err)
	}
	if err := publish("b", capability(false, csi.VolumeCapability_AccessMode_SINGLE_NODE_MULTI_WRITER, "ext4")); err != nil {
		t.Fatalf("multi writer: %v", err)
	}
}

// Wrong requests and states: missing fields INVALID_ARGUMENT, no publish context INVALID_ARGUMENT,
// a missing disk NOT_FOUND, another disk on the name FAILED_PRECONDITION, publish before stage
// FAILED_PRECONDITION, stats/expand/health of a missing path NOT_FOUND, a busy volume ABORTED.
func TestNodeErrors(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	staging, target := filepath.Join(n.dir, "staging"), filepath.Join(n.dir, "target")
	c := capability(false, csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER, "")
	pc := publishContext(testVolumeID, BusSCSI)
	stage := func(r *csi.NodeStageVolumeRequest) error { _, err := n.NodeStageVolume(ctx, r); return err }
	for name, r := range map[string]*csi.NodeStageVolumeRequest{
		"no id":         {StagingTargetPath: staging, VolumeCapability: c, PublishContext: pc},
		"no path":       {VolumeId: testVolumeID, VolumeCapability: c, PublishContext: pc},
		"no capability": {VolumeId: testVolumeID, StagingTargetPath: staging, PublishContext: pc},
		"no context":    {VolumeId: testVolumeID, StagingTargetPath: staging, VolumeCapability: c},
		"btrfs":         {VolumeId: testVolumeID, StagingTargetPath: staging, VolumeCapability: c, PublishContext: pc, VolumeContext: map[string]string{contextFSType: "btrfs"}},
		"many writers":  {VolumeId: testVolumeID, StagingTargetPath: staging, PublishContext: pc, VolumeCapability: capability(false, csi.VolumeCapability_AccessMode_MULTI_NODE_MULTI_WRITER, "")},
	} {
		if err := stage(r); code(err) != codes.InvalidArgument {
			t.Errorf("%s: %v", name, err)
		}
	}
	_, err := n.NodePublishVolume(ctx, &csi.NodePublishVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		TargetPath: target, VolumeCapability: c, PublishContext: pc})
	if code(err) != codes.FailedPrecondition {
		t.Errorf("publish before stage: %v", err)
	}
	// The staging path holds another disk.
	if err := os.MkdirAll(staging, 0o750); err != nil {
		t.Fatal(err)
	}
	if err := n.mounter.Mount("/dev/other", staging, "ext4", nil); err != nil {
		t.Fatal(err)
	}
	if err := stage(&csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging, VolumeCapability: c,
		PublishContext: pc}); code(err) != codes.FailedPrecondition {
		t.Errorf("staging path holds another disk: %v", err)
	}
	missing := filepath.Join(n.dir, "missing")
	if _, err := n.NodeGetVolumeStats(ctx, &csi.NodeGetVolumeStatsRequest{VolumeId: testVolumeID, VolumePath: missing}); code(err) != codes.NotFound {
		t.Errorf("stats: %v", err)
	}
	if _, err := n.NodeGetVolumeStats(ctx, &csi.NodeGetVolumeStatsRequest{VolumeId: testVolumeID, VolumePath: n.dir}); code(err) != codes.NotFound {
		t.Errorf("stats of a directory with no mount: %v", err)
	}
	if _, err := n.NodeExpandVolume(ctx, &csi.NodeExpandVolumeRequest{VolumeId: testVolumeID, VolumePath: missing}); code(err) != codes.NotFound {
		t.Errorf("expand: %v", err)
	}
	if _, err := n.NodeGetVolumeHealth(ctx, &csi.NodeGetVolumeHealthRequest{VolumeId: testVolumeID, VolumePublishPath: missing}); code(err) != codes.NotFound {
		t.Errorf("health: %v", err)
	}
	// Busy volume.
	unlock, err := n.lock(testVolumeID)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := n.NodeUnpublishVolume(ctx, &csi.NodeUnpublishVolumeRequest{VolumeId: testVolumeID, TargetPath: target}); code(err) != codes.Aborted {
		t.Errorf("busy: %v", err)
	}
	unlock()
	// Devices that answer "not there" and "another disk".
	for want, devErr := range map[codes.Code]error{codes.NotFound: errNoDevice, codes.FailedPrecondition: errWrongDevice} {
		n.Node.devices = errDevices{devErr}
		if err := stage(&csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: filepath.Join(n.dir, "s2"),
			VolumeCapability: c, PublishContext: pc}); code(err) != want {
			t.Errorf("%v: %v", devErr, err)
		}
	}
}

type errDevices struct{ err error }

func (e errDevices) Find(context.Context, Disk) (string, error) { return "", e.err }
func (e errDevices) Lookup(Disk) (string, error)                { return "", e.err }
func (e errDevices) Rescan(string) error                        { return e.err }

// Health: INACCESSIBLE when the disk left the VM, another device holds its name or the publish
// path lost its mount.
func TestNodeVolumeHealth(t *testing.T) {
	n := newTestNode(t, testVMID, "orb")
	ctx := context.Background()
	staging, target := filepath.Join(n.dir, "staging"), filepath.Join(n.dir, "target")
	c := capability(false, csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER, "")
	pc := publishContext(testVolumeID, BusSCSI)
	if _, err := n.NodeStageVolume(ctx, &csi.NodeStageVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		VolumeCapability: c, PublishContext: pc}); err != nil {
		t.Fatal(err)
	}
	if _, err := n.NodePublishVolume(ctx, &csi.NodePublishVolumeRequest{VolumeId: testVolumeID, StagingTargetPath: staging,
		TargetPath: target, VolumeCapability: c, PublishContext: pc}); err != nil {
		t.Fatal(err)
	}
	reason := func() string {
		t.Helper()
		h, err := n.NodeGetVolumeHealth(ctx, &csi.NodeGetVolumeHealthRequest{VolumeId: testVolumeID, VolumePublishPath: target,
			StagingTargetPath: staging})
		if err != nil || h.VolumeHealth.VolumeId != testVolumeID {
			t.Fatalf("%v %v", h, err)
		}
		if len(h.VolumeHealth.HealthStatuses) == 0 {
			return ""
		}
		if h.VolumeHealth.HealthStatuses[0].Status != csi.VolumeHealthErrorType_INACCESSIBLE {
			t.Fatalf("%v", h)
		}
		return h.VolumeHealth.HealthStatuses[0].Reason
	}
	if r := reason(); r != "" {
		t.Fatalf("healthy volume: %s", r)
	}
	if err := n.mounter.Unmount(target); err != nil {
		t.Fatal(err)
	}
	if r := reason(); r != "NotMounted" {
		t.Fatalf("unmounted: %s", r)
	}
	if err := os.Remove(filepath.Join(n.devices.dir, "wwn-0x50193a1b2c3d47e5")); err != nil {
		t.Fatal(err)
	}
	if r := reason(); r != "DiskMissing" {
		t.Fatalf("detached: %s", r)
	}
	n.Node.devices = errDevices{errWrongDevice}
	if r := reason(); r != "WrongDevice" {
		t.Fatalf("wrong device: %s", r)
	}
	if _, err := n.NodeGetVolumeHealth(ctx, &csi.NodeGetVolumeHealthRequest{VolumeId: "not-a-uuid"}); code(err) != codes.NotFound {
		t.Fatalf("not an id: %v", err)
	}
}
