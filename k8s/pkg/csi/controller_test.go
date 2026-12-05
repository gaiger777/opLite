package csi

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Design §8.2's error table.
func TestErrorCodes(t *testing.T) {
	api := func(st int, code string) error { return &orbclient.Error{Status: st, Code: code, Message: "m"} }
	cases := []struct {
		err  error
		want codes.Code
	}{
		{api(404, "not_found"), codes.NotFound},
		{api(403, "fence_violation"), codes.PermissionDenied},
		{api(403, "forbidden"), codes.PermissionDenied},
		{api(401, "token_expired"), codes.Unauthenticated},
		{api(409, "volume_in_use"), codes.FailedPrecondition},
		{api(409, "volume_has_snapshots"), codes.FailedPrecondition},
		{api(400, "snapshot_unsupported"), codes.FailedPrecondition},
		{api(409, "hotplug_unavailable"), codes.ResourceExhausted},
		{api(409, "quota_exceeded"), codes.ResourceExhausted},
		{api(409, "no_capacity"), codes.ResourceExhausted},
		{api(409, "vm_busy"), codes.Aborted},
		{api(412, "revision_mismatch"), codes.Aborted},
		{api(409, "cluster_upgrading"), codes.Unavailable},
		{api(503, "cluster_upgrading"), codes.Unavailable},
		{api(503, "cluster_no_quorum"), codes.Unavailable},
		{api(409, "name_taken"), codes.AlreadyExists},
		{api(409, "something_new"), codes.FailedPrecondition},
		{api(400, "invalid_request"), codes.InvalidArgument},
		{api(500, "internal"), codes.Internal},
		{api(502, ""), codes.Unavailable},
		{&orbclient.NameConflictError{Kind: "volume", Name: "a", Reason: "size"}, codes.AlreadyExists},
		{&orbclient.MissingFeaturesError{Missing: []string{"disk-attach"}}, codes.Unavailable},
		{&orbclient.TransportError{Err: errors.New("refused")}, codes.Unavailable},
		{&orbclient.TaskError{ID: "t", Message: "boom"}, codes.Internal},
		{fmt.Errorf("waiting: %w", context.DeadlineExceeded), codes.DeadlineExceeded},
		{&orbclient.TransportError{Err: context.DeadlineExceeded}, codes.DeadlineExceeded},
		{context.Canceled, codes.Canceled},
		{orbclient.ErrBadPageToken, codes.Aborted},
		{errors.New("other"), codes.Internal},
	}
	for _, c := range cases {
		if got := Code(c.err); got != c.want {
			t.Errorf("%v: %s, want %s", c.err, got, c.want)
		}
		if got := status.Code(Status(c.err)); got != c.want {
			t.Errorf("Status(%v): %s", c.err, got)
		}
	}
	keep := status.Error(codes.OutOfRange, "x")
	if Status(keep) != keep || Status(nil) != nil {
		t.Error("status passthrough")
	}
}

func TestVolumeSize(t *testing.T) {
	cases := []struct {
		required, limit, min int64
		want                 int64
		code                 codes.Code
	}{
		{0, 0, 0, GiB, codes.OK},
		{1, 0, 0, GiB, codes.OK},
		{GiB, 0, 0, GiB, codes.OK},
		{GiB + 1, 0, 0, 2 * GiB, codes.OK},
		{1500 << 20, 1600 << 20, 0, 1500 << 20, codes.OK}, // the GiB size passes the limit: 512-byte steps
		{1000, 1200, 0, 1024, codes.OK},
		{0, 100 << 20, 0, 100 << 20, codes.OK},
		{0, 0, 3*GiB + 5, 4 * GiB, codes.OK}, // at least the source
		{2 * GiB, GiB, 0, 0, codes.OutOfRange},
		{1001, 1020, 0, 0, codes.OutOfRange},
		{-1, 0, 0, 0, codes.InvalidArgument},
	}
	for _, c := range cases {
		got, err := volumeSize(&csi.CapacityRange{RequiredBytes: c.required, LimitBytes: c.limit}, c.min)
		if status.Code(err) != c.code || (err == nil && got != c.want) {
			t.Errorf("required %d limit %d min %d: %d %v, want %d %s", c.required, c.limit, c.min, got, err, c.want, c.code)
		}
	}
	if got, _ := volumeSize(nil, 0); got != GiB {
		t.Errorf("no range: %d", got)
	}
}

func TestCapabilities(t *testing.T) {
	mount := func(fs string, mode csi.VolumeCapability_AccessMode_Mode) *csi.VolumeCapability {
		return &csi.VolumeCapability{
			AccessType: &csi.VolumeCapability_Mount{Mount: &csi.VolumeCapability_MountVolume{FsType: fs}},
			AccessMode: &csi.VolumeCapability_AccessMode{Mode: mode},
		}
	}
	block := &csi.VolumeCapability{
		AccessType: &csi.VolumeCapability_Block{Block: &csi.VolumeCapability_BlockVolume{}},
		AccessMode: &csi.VolumeCapability_AccessMode{Mode: csi.VolumeCapability_AccessMode_SINGLE_NODE_SINGLE_WRITER},
	}
	ok := []*csi.VolumeCapability{
		mount("", csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER),
		mount("ext4", csi.VolumeCapability_AccessMode_SINGLE_NODE_MULTI_WRITER),
		mount("xfs", csi.VolumeCapability_AccessMode_SINGLE_NODE_SINGLE_WRITER),
		block,
	}
	for _, c := range ok {
		if why := supportedCapability(c); why != "" {
			t.Errorf("%v: %s", c, why)
		}
	}
	bad := []*csi.VolumeCapability{
		nil,
		mount("btrfs", csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER),
		mount("ext4", csi.VolumeCapability_AccessMode_MULTI_NODE_MULTI_WRITER),
		mount("ext4", csi.VolumeCapability_AccessMode_MULTI_NODE_READER_ONLY),
		{AccessMode: &csi.VolumeCapability_AccessMode{Mode: csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER}},
	}
	for _, c := range bad {
		if supportedCapability(c) == "" {
			t.Errorf("%v accepted", c)
		}
	}
	if status.Code(checkCapabilities(nil)) != codes.InvalidArgument {
		t.Error("no capabilities")
	}
	if !isBlock(block) || isBlock(ok[0]) {
		t.Error("isBlock")
	}
}

func TestParameters(t *testing.T) {
	p, err := parseParams(map[string]string{
		"pool": "ceph", "fsType": "xfs", "format": "raw", "bus": "virtio-blk",
		"csi.storage.k8s.io/pvc/name": "data", "csi.storage.k8s.io/pvc/namespace": "app", "csi.storage.k8s.io/pv/name": "pvc-1",
		"csi.storage.k8s.io/fstype": "xfs",
	})
	if err != nil {
		t.Fatal(err)
	}
	if p.pool != "ceph" || p.fsType != "xfs" || p.format != "raw" || p.bus != BusVirtioBlk ||
		p.labels[naming.PVCLabel] != "app/data" || p.labels[naming.PVLabel] != "pvc-1" {
		t.Fatalf("%+v", p)
	}
	p, _ = parseParams(map[string]string{"pool": "local"})
	if p.bus != BusSCSI || len(p.labels) != 0 {
		t.Fatalf("defaults %+v", p)
	}
	for _, bad := range []map[string]string{
		{}, {"fsType": "ext4"}, {"pool": "a", "fsType": "btrfs"}, {"pool": "a", "format": "vmdk"},
		{"pool": "a", "bus": "sata"}, {"pool": "a", "replicas": "3"},
	} {
		if _, err := parseParams(bad); err == nil {
			t.Errorf("%v accepted", bad)
		}
	}
}

func TestTopology(t *testing.T) {
	node := "01a2-node"
	pool := &orbclient.Pool{}
	vol := &orbclient.Volume{}
	vol.Status.Node = &node
	pool.Spec.Backend.Kind = "rbd"
	if got := volumeTopology("lab", pool, vol)[0].Segments; len(got) != 1 || got[naming.TopologyRegion] != "lab" {
		t.Errorf("shared: %v", got)
	}
	pool.Spec.Backend.Kind = "lvm-thin"
	if got := volumeTopology("lab", pool, vol)[0].Segments; got[naming.TopologyNode] != node {
		t.Errorf("local: %v", got)
	}
	region := func(r string) *csi.Topology {
		return &csi.Topology{Segments: map[string]string{naming.TopologyRegion: r}}
	}
	for _, c := range []struct {
		req  *csi.TopologyRequirement
		want bool
	}{
		{nil, true},
		{&csi.TopologyRequirement{}, true},
		{&csi.TopologyRequirement{Requisite: []*csi.Topology{region("lab")}}, true},
		{&csi.TopologyRequirement{Requisite: []*csi.Topology{region("other"), region("lab")}}, true},
		{&csi.TopologyRequirement{Requisite: []*csi.Topology{{Segments: map[string]string{"zone": "a"}}}}, true},
		{&csi.TopologyRequirement{Requisite: []*csi.Topology{region("other")}}, false},
	} {
		if regionAllowed(c.req, "lab") != c.want {
			t.Errorf("%v: %v", c.req, !c.want)
		}
	}
}

func TestLoadConfig(t *testing.T) {
	dir := t.TempDir()
	good := filepath.Join(dir, "config.yaml")
	if err := os.WriteFile(good, []byte("url: \"https://n1:8006\"\ntoken: \"secret\"\n"+
		"ca_fingerprint: \"sha256:ab\"\ncluster: \"prod\"\nregion: \"lab\"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	c, err := LoadConfig(good)
	if err != nil || c.URL != "https://n1:8006" || c.Token != "secret" || c.Cluster != "prod" || c.Region != "lab" || c.CAFingerprint != "sha256:ab" {
		t.Fatalf("%+v %v", c, err)
	}
	bad := filepath.Join(dir, "bad.yaml")
	_ = os.WriteFile(bad, []byte("url: x\n"), 0o600)
	if _, err := LoadConfig(bad); err == nil || !strings.Contains(err.Error(), "cluster, token") {
		t.Fatalf("%v", err)
	}
	if _, err := LoadConfig(filepath.Join(dir, "missing.yaml")); err == nil {
		t.Fatal("missing file")
	}
}

func TestListen(t *testing.T) {
	dir, err := os.MkdirTemp("", "csi")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	sock := filepath.Join(dir, "a.sock")
	_ = os.WriteFile(sock, nil, 0o600) // an old socket file is replaced
	l, err := Listen("unix://" + sock)
	if err != nil {
		t.Fatal(err)
	}
	_ = l.Close()
	for _, bad := range []string{"http://x", "unix://", "::"} {
		if _, err := Listen(bad); err == nil {
			t.Errorf("%q accepted", bad)
		}
	}
}

// Requests without their required fields are INVALID_ARGUMENT before any API call (the driver here has
// no reachable server).
func TestRequiredFields(t *testing.T) {
	d := &Driver{region: "lab"}
	ctx := context.Background()
	calls := []func() error{
		func() error { _, err := d.CreateVolume(ctx, &csi.CreateVolumeRequest{}); return err },
		func() error { _, err := d.CreateVolume(ctx, &csi.CreateVolumeRequest{Name: "a"}); return err },
		func() error { _, err := d.DeleteVolume(ctx, &csi.DeleteVolumeRequest{}); return err },
		func() error {
			_, err := d.ControllerPublishVolume(ctx, &csi.ControllerPublishVolumeRequest{})
			return err
		},
		func() error {
			_, err := d.ControllerPublishVolume(ctx, &csi.ControllerPublishVolumeRequest{VolumeId: "v"})
			return err
		},
		func() error {
			_, err := d.ControllerPublishVolume(ctx, &csi.ControllerPublishVolumeRequest{VolumeId: "v", NodeId: "n"})
			return err
		},
		func() error {
			_, err := d.ControllerUnpublishVolume(ctx, &csi.ControllerUnpublishVolumeRequest{})
			return err
		},
		func() error {
			_, err := d.ValidateVolumeCapabilities(ctx, &csi.ValidateVolumeCapabilitiesRequest{})
			return err
		},
		func() error {
			_, err := d.ControllerExpandVolume(ctx, &csi.ControllerExpandVolumeRequest{})
			return err
		},
		func() error {
			_, err := d.ControllerExpandVolume(ctx, &csi.ControllerExpandVolumeRequest{VolumeId: "v"})
			return err
		},
		func() error { _, err := d.CreateSnapshot(ctx, &csi.CreateSnapshotRequest{}); return err },
		func() error { _, err := d.CreateSnapshot(ctx, &csi.CreateSnapshotRequest{Name: "s"}); return err },
		func() error { _, err := d.DeleteSnapshot(ctx, &csi.DeleteSnapshotRequest{}); return err },
		func() error { _, err := d.ControllerGetVolume(ctx, &csi.ControllerGetVolumeRequest{}); return err },
		func() error { _, err := d.ListVolumes(ctx, &csi.ListVolumesRequest{MaxEntries: -1}); return err },
		func() error { _, err := d.ListSnapshots(ctx, &csi.ListSnapshotsRequest{MaxEntries: -1}); return err },
	}
	for i, call := range calls {
		if code := status.Code(call()); code != codes.InvalidArgument {
			t.Errorf("call %d: %s", i, code)
		}
	}
}
