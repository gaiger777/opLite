package csi

import (
	"context"
	"flag"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/container-storage-interface/spec/lib/go/csi"
	"github.com/kubernetes-csi/csi-test/v5/pkg/sanity"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials/insecure"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/types/known/wrapperspb"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbtest"
)

// stubNode is the node service csi-sanity needs to run the controller tests (88-6): NodeGetInfo names
// a devserver VM (the node the controller attaches to) with the region topology; unpublish and
// unstage — csi-sanity's cleanup — have nothing to undo. Staging, publishing, stats and expansion
// are the real node plugin's (88-7); csi-sanity's "Node Service" tests are skipped here.
type stubNode struct {
	csi.UnimplementedNodeServer
	csi.UnimplementedIdentityServer
	nodeID, region string
}

func (n *stubNode) NodeGetInfo(context.Context, *csi.NodeGetInfoRequest) (*csi.NodeGetInfoResponse, error) {
	return &csi.NodeGetInfoResponse{
		NodeId:             n.nodeID,
		MaxVolumesPerNode:  32,
		AccessibleTopology: &csi.Topology{Segments: map[string]string{naming.TopologyRegion: n.region}},
	}, nil
}

func (n *stubNode) NodeGetCapabilities(context.Context, *csi.NodeGetCapabilitiesRequest) (*csi.NodeGetCapabilitiesResponse, error) {
	return &csi.NodeGetCapabilitiesResponse{}, nil
}

func (n *stubNode) NodeUnpublishVolume(context.Context, *csi.NodeUnpublishVolumeRequest) (*csi.NodeUnpublishVolumeResponse, error) {
	return &csi.NodeUnpublishVolumeResponse{}, nil
}

func (n *stubNode) NodeUnstageVolume(context.Context, *csi.NodeUnstageVolumeRequest) (*csi.NodeUnstageVolumeResponse, error) {
	return &csi.NodeUnstageVolumeResponse{}, nil
}

func (n *stubNode) GetPluginCapabilities(context.Context, *csi.GetPluginCapabilitiesRequest) (*csi.GetPluginCapabilitiesResponse, error) {
	return &csi.GetPluginCapabilitiesResponse{Capabilities: []*csi.PluginCapability{{Type: &csi.PluginCapability_Service_{
		Service: &csi.PluginCapability_Service{Type: csi.PluginCapability_Service_VOLUME_ACCESSIBILITY_CONSTRAINTS},
	}}}}, nil
}

func (n *stubNode) Probe(context.Context, *csi.ProbeRequest) (*csi.ProbeResponse, error) {
	return &csi.ProbeResponse{Ready: wrapperspb.Bool(true)}, nil
}

func (n *stubNode) GetPluginInfo(context.Context, *csi.GetPluginInfoRequest) (*csi.GetPluginInfoResponse, error) {
	return &csi.GetPluginInfoResponse{Name: naming.DriverName, VendorVersion: "test"}, nil
}

// env is a devserver with cluster c1's credentials, a running VM of c1 and a controller serving on a
// unix socket.
type env struct {
	srv        *orbtest.Server
	creds      *orbtest.Credentials
	driver     *Driver
	vm         string
	dir        string
	controller string
	conn       *grpc.ClientConn
}

func quietLog() *slog.Logger {
	if os.Getenv("CSI_TEST_LOG") != "" {
		return slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelDebug}))
	}
	return slog.New(slog.NewTextHandler(io.Discard, nil))
}

func startEnv(t *testing.T, devserverArgs ...string) *env {
	t.Helper()
	s := orbtest.Start(t, devserverArgs...)
	creds := s.NewCredentials(t, "c1", "local")
	vm := s.NewVM(t, creds, "c1-node", true, true)
	d, err := NewDriver(context.Background(), Config{
		URL: s.URL, Token: creds.CSI, CAFingerprint: s.CAFingerprint, Cluster: "c1",
	}, "test", quietLog())
	if err != nil {
		t.Fatal(err)
	}
	d.Client().Poll = 20 * time.Millisecond
	// unix socket paths are short (104 bytes on macOS)
	dir, err := os.MkdirTemp("", "csi")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	e := &env{srv: s, creds: creds, driver: d, vm: vm, dir: dir, controller: "unix://" + filepath.Join(dir, "controller.sock")}
	gs := NewServer(quietLog())
	d.Register(gs)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	l, err := Listen(e.controller)
	if err != nil {
		t.Fatal(err)
	}
	go func() { done <- ServeListener(ctx, gs, l) }()
	t.Cleanup(func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	})
	e.conn, err = grpc.NewClient(e.controller, grpc.WithTransportCredentials(insecure.NewCredentials()))
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = e.conn.Close() })
	return e
}

// serveNode serves the stub node service and returns its endpoint.
func (e *env) serveNode(t *testing.T) string {
	endpoint := "unix://" + filepath.Join(e.dir, "node.sock")
	gs := grpc.NewServer()
	n := &stubNode{nodeID: e.vm, region: e.driver.Region()}
	csi.RegisterNodeServer(gs, n)
	csi.RegisterIdentityServer(gs, n)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	l, err := Listen(endpoint)
	if err != nil {
		t.Fatal(err)
	}
	go func() { done <- ServeListener(ctx, gs, l) }()
	t.Cleanup(func() { cancel(); <-done })
	return endpoint
}

// csi-sanity v5.6 against orbivisor-devserver: identity, controller (create/delete with idempotency,
// sources, publish/unpublish, validate, expand, list with paging), snapshots. The "Node Service" tests
// are skipped (88-7 brings the node plugin); the rest needs no node but NodeGetInfo.
func TestSanityController(t *testing.T) {
	e := startEnv(t)
	node := e.serveNode(t)
	cfg := sanity.NewTestConfig()
	cfg.Address = node
	cfg.ControllerAddress = e.controller
	cfg.TargetPath = filepath.Join(e.dir, "target")
	cfg.StagingPath = filepath.Join(e.dir, "staging")
	cfg.TestVolumeParameters = map[string]string{ParamPool: "local"}
	cfg.TestVolumeSize = GiB
	cfg.TestVolumeExpandSize = 2 * GiB
	if err := flag.Set("ginkgo.skip", "Node Service"); err != nil {
		t.Fatal(err)
	}
	sanity.Test(t, cfg)
}

// Cluster c1's controller cannot delete cluster c2's volume (same pool, visible to both): the
// server's fence answers 403 → PERMISSION_DENIED, and the volume stays.
func TestDeletingOutsideTheFenceIsPermissionDenied(t *testing.T) {
	e := startEnv(t)
	ctx := context.Background()
	c2 := e.srv.NewCredentials(t, "c2", "local")
	other, err := e.srv.Client(c2.CSI, "csi")
	if err != nil {
		t.Fatal(err)
	}
	d2, err := NewDriver(ctx, Config{URL: e.srv.URL, Token: c2.CSI, CAFingerprint: e.srv.CAFingerprint, Cluster: "c2"}, "test", quietLog())
	if err != nil {
		t.Fatal(err)
	}
	d2.Client().Poll = 20 * time.Millisecond
	created, err := d2.CreateVolume(ctx, &csi.CreateVolumeRequest{
		Name:               "pvc-of-c2",
		VolumeCapabilities: []*csi.VolumeCapability{mountRWO()},
		Parameters:         map[string]string{ParamPool: "local"},
	})
	if err != nil {
		t.Fatal(err)
	}
	ctrl := csi.NewControllerClient(e.conn)
	_, err = ctrl.DeleteVolume(ctx, &csi.DeleteVolumeRequest{VolumeId: created.Volume.VolumeId})
	if status.Code(err) != codes.PermissionDenied {
		t.Fatalf("delete from c1: %v", err)
	}
	if _, err := other.Volume(ctx, created.Volume.VolumeId); err != nil {
		t.Fatalf("the volume is gone: %v", err)
	}
	// Attaching c2's volume to c1's VM is refused the same way.
	_, err = ctrl.ControllerPublishVolume(ctx, &csi.ControllerPublishVolumeRequest{
		VolumeId: created.Volume.VolumeId, NodeId: e.vm, VolumeCapability: mountRWO(),
	})
	if status.Code(err) != codes.PermissionDenied {
		t.Fatalf("publish c2's volume on c1's node: %v", err)
	}
	// Nor can c1 copy or snapshot c2's volume (its data is c2's).
	_, err = ctrl.CreateVolume(ctx, &csi.CreateVolumeRequest{
		Name: "pvc-copy", VolumeCapabilities: []*csi.VolumeCapability{mountRWO()}, Parameters: map[string]string{ParamPool: "local"},
		VolumeContentSource: &csi.VolumeContentSource{Type: &csi.VolumeContentSource_Volume{
			Volume: &csi.VolumeContentSource_VolumeSource{VolumeId: created.Volume.VolumeId},
		}},
	})
	if status.Code(err) != codes.PermissionDenied {
		t.Fatalf("clone of c2's volume: %v", err)
	}
	_, err = ctrl.CreateSnapshot(ctx, &csi.CreateSnapshotRequest{Name: "snap-of-c2", SourceVolumeId: created.Volume.VolumeId})
	if status.Code(err) != codes.PermissionDenied {
		t.Fatalf("snapshot of c2's volume: %v", err)
	}
	// c1 does not list c2's volume.
	list, err := ctrl.ListVolumes(ctx, &csi.ListVolumesRequest{})
	if err != nil || len(list.Entries) != 0 {
		t.Fatalf("%v %v", list, err)
	}
}

// A cluster in a rolling upgrade (devserver without volume-snapshots): Probe fails naming the
// feature, snapshot RPCs are UNAVAILABLE (the CO retries), the rest works.
func TestMixedVersionIsUnavailable(t *testing.T) {
	e := startEnv(t, "--without-feature", "volume-snapshots")
	ctx := context.Background()
	_, err := csi.NewIdentityClient(e.conn).Probe(ctx, &csi.ProbeRequest{})
	if status.Code(err) != codes.FailedPrecondition || !strings.Contains(status.Convert(err).Message(), "volume-snapshots") {
		t.Fatalf("probe: %v", err)
	}
	ctrl := csi.NewControllerClient(e.conn)
	vol, err := ctrl.CreateVolume(ctx, &csi.CreateVolumeRequest{
		Name: "pvc-1", VolumeCapabilities: []*csi.VolumeCapability{mountRWO()}, Parameters: map[string]string{ParamPool: "local"},
	})
	if err != nil {
		t.Fatal(err)
	}
	_, err = ctrl.CreateSnapshot(ctx, &csi.CreateSnapshotRequest{Name: "snap-1", SourceVolumeId: vol.Volume.VolumeId})
	if status.Code(err) != codes.Unavailable {
		t.Fatalf("snapshot: %v", err)
	}
	_, err = ctrl.CreateVolume(ctx, &csi.CreateVolumeRequest{
		Name: "pvc-2", VolumeCapabilities: []*csi.VolumeCapability{mountRWO()}, Parameters: map[string]string{ParamPool: "local"},
		VolumeContentSource: &csi.VolumeContentSource{Type: &csi.VolumeContentSource_Volume{
			Volume: &csi.VolumeContentSource_VolumeSource{VolumeId: vol.Volume.VolumeId},
		}},
	})
	if status.Code(err) != codes.Unavailable {
		t.Fatalf("clone: %v", err)
	}
}

// Publish hands the node how to find the disk (naming's WWN and serial on the scsi bus), and the
// listing shows where the volume is attached; unpublish twice is fine.
func TestPublishContextAndPublishedNodes(t *testing.T) {
	e := startEnv(t)
	ctx := context.Background()
	ctrl := csi.NewControllerClient(e.conn)
	vol, err := ctrl.CreateVolume(ctx, &csi.CreateVolumeRequest{
		Name: "pvc-pub", VolumeCapabilities: []*csi.VolumeCapability{mountRWO()},
		Parameters: map[string]string{ParamPool: "local", "csi.storage.k8s.io/pvc/name": "data",
			"csi.storage.k8s.io/pvc/namespace": "app", "csi.storage.k8s.io/pv/name": "pvc-pub"},
		CapacityRange: &csi.CapacityRange{RequiredBytes: 1500 << 20},
	})
	if err != nil {
		t.Fatal(err)
	}
	id := vol.Volume.VolumeId
	if vol.Volume.CapacityBytes != 2*GiB {
		t.Fatalf("size %d", vol.Volume.CapacityBytes)
	}
	topo := vol.Volume.AccessibleTopology[0].Segments
	if topo[naming.TopologyRegion] != e.driver.Region() || topo[naming.TopologyNode] != e.srv.Node {
		t.Fatalf("topology %v", topo)
	}
	v, err := e.srv.Admin.Volume(ctx, id)
	if err != nil {
		t.Fatal(err)
	}
	for k, want := range map[string]string{naming.ClusterLabel: "c1", naming.PVCLabel: "app/data", naming.PVLabel: "pvc-pub",
		naming.ManagedByLabel: naming.ManagedByValue} {
		if v.Labels[k] != want {
			t.Errorf("label %s = %q, want %q", k, v.Labels[k], want)
		}
	}
	pub, err := ctrl.ControllerPublishVolume(ctx, &csi.ControllerPublishVolumeRequest{
		VolumeId: id, NodeId: e.vm, VolumeCapability: mountRWO(), VolumeContext: vol.Volume.VolumeContext,
	})
	if err != nil {
		t.Fatal(err)
	}
	wwn, _ := naming.WWN(id)
	serial, _ := naming.Serial(id)
	if pub.PublishContext["wwn"] != wwn || pub.PublishContext["serial"] != serial || pub.PublishContext["bus"] != BusSCSI {
		t.Fatalf("%v", pub.PublishContext)
	}
	got, err := ctrl.ControllerGetVolume(ctx, &csi.ControllerGetVolumeRequest{VolumeId: id})
	if err != nil || len(got.Status.PublishedNodeIds) != 1 || got.Status.PublishedNodeIds[0] != e.vm {
		t.Fatalf("%v %v", got, err)
	}
	// Attached: not deletable (FAILED_PRECONDITION), expandable online.
	if _, err := ctrl.DeleteVolume(ctx, &csi.DeleteVolumeRequest{VolumeId: id}); status.Code(err) != codes.FailedPrecondition {
		t.Fatalf("delete attached: %v", err)
	}
	exp, err := ctrl.ControllerExpandVolume(ctx, &csi.ControllerExpandVolumeRequest{VolumeId: id,
		CapacityRange: &csi.CapacityRange{RequiredBytes: 3 * GiB}, VolumeCapability: mountRWO()})
	if err != nil || exp.CapacityBytes != 3*GiB || !exp.NodeExpansionRequired {
		t.Fatalf("%v %v", exp, err)
	}
	// (The devserver's fake hypervisor does not grow a running VM's disk, so the server records the
	// old size again: the shrink check below uses a limit below the first size.)
	_, err = ctrl.ControllerExpandVolume(ctx, &csi.ControllerExpandVolumeRequest{VolumeId: id,
		CapacityRange: &csi.CapacityRange{RequiredBytes: GiB / 2, LimitBytes: GiB}})
	if status.Code(err) != codes.OutOfRange {
		t.Fatalf("shrink: %v", err)
	}
	for range 2 {
		if _, err := ctrl.ControllerUnpublishVolume(ctx, &csi.ControllerUnpublishVolumeRequest{VolumeId: id, NodeId: e.vm}); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := ctrl.DeleteVolume(ctx, &csi.DeleteVolumeRequest{VolumeId: id}); err != nil {
		t.Fatal(err)
	}
}

func mountRWO() *csi.VolumeCapability {
	return &csi.VolumeCapability{
		AccessType: &csi.VolumeCapability_Mount{Mount: &csi.VolumeCapability_MountVolume{FsType: "ext4"}},
		AccessMode: &csi.VolumeCapability_AccessMode{Mode: csi.VolumeCapability_AccessMode_SINGLE_NODE_WRITER},
	}
}
