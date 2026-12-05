package orbclient_test

import (
	"context"
	"errors"
	"testing"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
	"github.com/gaiger777/opLite/k8s/internal/orbtest"
)

// Against orbivisor-devserver with the CSI token of `k8s credentials`: the features are there, a
// volume made with the token carries the fence label, attaches with the naming serial/WWN and
// detaches; another cluster's token cannot delete it or attach it (403 fence_violation), nor can the
// token attach a volume outside its fence.
func TestDevserverVolumeAttachAndFence(t *testing.T) {
	s := orbtest.Start(t)
	ctx := context.Background()
	a := s.NewCredentials(t, "c1", "local")
	b := s.NewCredentials(t, "c2", "local")
	vm := s.NewVM(t, a, "c1-worker", true, true)
	csiA, err := s.Client(a.CSI, "csi")
	if err != nil {
		t.Fatal(err)
	}
	csiB, err := s.Client(b.CSI, "csi")
	if err != nil {
		t.Fatal(err)
	}
	f, err := csiA.RequireFeatures(ctx, orbclient.FeatureDiskIDs, orbclient.FeatureDiskAttach,
		orbclient.FeatureVolumeSnapshots, orbclient.FeatureK8sIntegration)
	if err != nil || f.Name == "" {
		t.Fatal(f, err)
	}

	req := orbclient.CreateVolumeRequest{Name: "pvc-1", Labels: map[string]string{naming.PVLabel: "pvc-1"},
		Spec: orbclient.VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"}}
	same := func(v *orbclient.Volume) string {
		if v.Spec.SizeBytes != req.Spec.SizeBytes {
			return "size"
		}
		return ""
	}
	v, err := csiA.CreateVolume(ctx, req, same)
	if err != nil {
		t.Fatal(err)
	}
	if v.Labels[naming.ClusterLabel] != "c1" || v.Status.Phase != orbclient.VolumeReady {
		t.Fatalf("%+v", v)
	}
	// Again: the same volume.
	if again, err := csiA.CreateVolume(ctx, req, same); err != nil || again.ID != v.ID {
		t.Fatal(again, err)
	}
	req.Spec.SizeBytes = 2 << 30
	var nc *orbclient.NameConflictError
	if _, err := csiA.CreateVolume(ctx, req, same); !errors.As(err, &nc) {
		t.Fatalf("%v", err)
	}

	// The other cluster's token sees the unattached volume (same pool) but cannot delete it.
	if err := csiB.DeleteVolume(ctx, v.ID); !orbclient.HasCode(err, orbclient.CodeFenceViolation) {
		t.Fatalf("delete from c2: %v", err)
	}

	disk, err := csiA.AttachDisk(ctx, vm, orbclient.AttachRequest{Volume: v.ID, Bus: "scsi"})
	if err != nil {
		t.Fatal(err)
	}
	serial, _ := naming.Serial(v.ID)
	wwn, _ := naming.WWN(v.ID)
	if disk.Serial != serial || disk.WWN != wwn || disk.Bus != "scsi" {
		t.Fatalf("%+v, want %s %s", disk, serial, wwn)
	}
	// Attaching again is the same disk.
	if again, err := csiA.AttachDisk(ctx, vm, orbclient.AttachRequest{Volume: v.ID, Bus: "scsi"}); err != nil || again.WWN != wwn {
		t.Fatal(again, err)
	}
	listed, err := csiA.Volumes(ctx, naming.ClusterSelector("c1"))
	if err != nil || len(listed) != 1 || listed[0].ID != v.ID {
		t.Fatalf("%+v %v", listed, err)
	}
	vms, err := csiA.VMs(ctx, naming.ClusterSelector("c1"))
	if users := orbclient.DiskUsers(vms)[v.Name]; err != nil || len(users) != 1 || users[0] != vm {
		t.Fatalf("%+v %v", vms, err)
	}
	if l, _ := csiB.Volumes(ctx, naming.ClusterSelector("c2")); len(l) != 0 {
		t.Fatalf("c2 sees %+v", l)
	}

	// The other cluster's token: no attach to c1's VM (an attached volume belongs to the VM's folder,
	// which c2 does not see at all).
	if _, err := csiB.Volume(ctx, v.ID); !orbclient.IsNotFound(err) {
		t.Fatalf("c2 sees c1's attached volume: %v", err)
	}
	other, err := csiB.CreateVolume(ctx, orbclient.CreateVolumeRequest{Name: "pvc-b",
		Spec: orbclient.VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"}}, func(*orbclient.Volume) string { return "" })
	if err != nil {
		t.Fatal(err)
	}
	if _, err := csiB.AttachDisk(ctx, vm, orbclient.AttachRequest{Volume: other.ID}); !orbclient.IsNotFound(err) {
		t.Fatalf("attach to c1's VM from c2: %v", err)
	}
	if _, err := csiA.AttachDisk(ctx, vm, orbclient.AttachRequest{Volume: other.ID}); !orbclient.HasCode(err, orbclient.CodeFenceViolation) {
		t.Fatalf("attach c2's volume with c1's token: %v", err)
	}

	if err := csiA.DetachDisk(ctx, vm, v.ID); err != nil {
		t.Fatal(err)
	}
	if err := csiA.DetachDisk(ctx, vm, v.ID); err != nil {
		t.Fatal("second detach:", err)
	}
	if err := csiA.DeleteVolume(ctx, v.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := csiA.Volume(ctx, v.ID); !orbclient.IsNotFound(err) {
		t.Fatalf("deleted volume: %v", err)
	}
}

// A cluster in a rolling upgrade (a node without volume-snapshots): the feature check names it and the
// endpoints answer 409 cluster_upgrading.
func TestDevserverMixedVersion(t *testing.T) {
	s := orbtest.Start(t, "--without-feature", orbclient.FeatureVolumeSnapshots)
	ctx := context.Background()
	a := s.NewCredentials(t, "c1", "local")
	csi, err := s.Client(a.CSI, "csi")
	if err != nil {
		t.Fatal(err)
	}
	_, err = csi.RequireFeatures(ctx, orbclient.FeatureDiskAttach, orbclient.FeatureVolumeSnapshots)
	var m *orbclient.MissingFeaturesError
	if !errors.As(err, &m) || len(m.Missing) != 1 || m.Missing[0] != orbclient.FeatureVolumeSnapshots {
		t.Fatalf("%v", err)
	}
	v, err := csi.CreateVolume(ctx, orbclient.CreateVolumeRequest{Name: "pvc-1",
		Spec: orbclient.VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"}}, func(*orbclient.Volume) string { return "" })
	if err != nil {
		t.Fatal(err)
	}
	_, err = csi.CreateSnapshot(ctx, orbclient.CreateSnapshotRequest{Name: "snap-1", Volume: v.ID}, v.ID)
	if !orbclient.HasCode(err, orbclient.CodeClusterUpgrading) {
		t.Fatalf("%v", err)
	}
}
