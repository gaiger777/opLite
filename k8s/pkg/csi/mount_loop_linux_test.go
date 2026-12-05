package csi

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	mount "k8s.io/mount-utils"
)

// The real mounter on a loop device (root, Linux; ORBIVISOR_CSI_LOOP_TEST=1 — e.g. a privileged
// container): mkfs on the empty disk, the file system kept on the next mount, resize2fs after the
// disk grows, statfs.
func TestRealMounterOnALoopDevice(t *testing.T) {
	if os.Getenv("ORBIVISOR_CSI_LOOP_TEST") == "" {
		t.Skip("ORBIVISOR_CSI_LOOP_TEST is not set (needs root and loop devices)")
	}
	dir := t.TempDir()
	img, target := filepath.Join(dir, "disk.img"), filepath.Join(dir, "mnt")
	if err := os.WriteFile(img, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := os.Truncate(img, 64<<20); err != nil {
		t.Fatal(err)
	}
	out, err := exec.Command("losetup", "-f", "--show", img).Output()
	if err != nil {
		t.Fatal(err)
	}
	loop := strings.TrimSpace(string(out))
	t.Cleanup(func() { _ = exec.Command("losetup", "-d", loop).Run() })
	if err := os.Mkdir(target, 0o750); err != nil {
		t.Fatal(err)
	}
	m := NewMounter()
	if err := m.FormatAndMount(loop, target, "ext4", nil); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(target, "data"), []byte("kept"), 0o600); err != nil {
		t.Fatal(err)
	}
	before, err := fsStats(target)
	if err != nil || before.TotalBytes <= 0 || before.TotalInodes <= 0 {
		t.Fatalf("%+v %v", before, err)
	}
	if err := mount.CleanupMountPoint(target, m, true); err != nil {
		t.Fatal(err)
	}
	// Grown by the "hypervisor"; mounted again: not formatted over, then grown.
	if err := os.Truncate(img, 128<<20); err != nil {
		t.Fatal(err)
	}
	if err := exec.Command("losetup", "-c", loop).Run(); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(target, 0o750); err != nil {
		t.Fatal(err)
	}
	if err := m.FormatAndMount(loop, target, "ext4", nil); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = mount.CleanupMountPoint(target, m, true) })
	if raw, err := os.ReadFile(filepath.Join(target, "data")); err != nil || string(raw) != "kept" {
		t.Fatalf("the file system was made again: %q %v", raw, err)
	}
	if err := m.Resize(loop, target); err != nil {
		t.Fatal(err)
	}
	after, err := fsStats(target)
	if err != nil || after.TotalBytes < before.TotalBytes*3/2 {
		t.Fatalf("not grown: %+v → %+v %v", before, after, err)
	}
	if size, err := deviceSize(loop); err != nil || size != 128<<20 {
		t.Fatalf("device size %d %v", size, err)
	}
}
