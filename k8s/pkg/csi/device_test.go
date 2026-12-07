package csi

import (
	"context"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// fakeSys is a /dev/disk/by-id and /sys tree in a temporary directory.
type fakeSys struct {
	t               *testing.T
	root, byID, sys string
	devices         *SysDevices
}

func newFakeSys(t *testing.T) *fakeSys {
	root := t.TempDir()
	f := &fakeSys{t: t, root: root, byID: filepath.Join(root, "dev", "disk", "by-id"), sys: filepath.Join(root, "sys")}
	for _, d := range []string{f.byID, filepath.Join(f.sys, "class", "scsi_host", "host0"), filepath.Join(f.sys, "class", "scsi_host", "host1")} {
		if err := os.MkdirAll(d, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	for _, h := range []string{"host0", "host1"} {
		f.write(filepath.Join("sys", "class", "scsi_host", h, "scan"), "")
	}
	f.devices = &SysDevices{ByID: f.byID, Sys: f.sys, Timeout: 2 * time.Second, Poll: 5 * time.Millisecond}
	return f
}

func (f *fakeSys) write(rel, content string) {
	p := filepath.Join(f.root, rel)
	// Error, not Fatal: a test goroutine adds disks too
	if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
		f.t.Error(err)
	}
	if err := os.WriteFile(p, []byte(content), 0o644); err != nil {
		f.t.Error(err)
	}
}

// disk adds /dev/<dev>, its /sys identity file and its by-id link (as udev makes it: ../../<dev>).
func (f *fakeSys) disk(dev, link, sysFile, identity string) string {
	f.write(filepath.Join("dev", dev), "")
	f.write(filepath.Join("sys", "block", dev, sysFile), identity+"\n")
	// the link last, as udev adds it once the device is there
	if err := os.Symlink(filepath.Join("..", "..", dev), filepath.Join(f.byID, link)); err != nil {
		f.t.Error(err)
	}
	p, err := filepath.EvalSymlinks(filepath.Join(f.root, "dev", dev))
	if err != nil {
		f.t.Error(err)
	}
	return p
}

func (f *fakeSys) read(rel string) string {
	raw, _ := os.ReadFile(filepath.Join(f.root, rel))
	return string(raw)
}

const testVolumeID = "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"

func testDisk(bus string) Disk {
	d, _ := diskOfVolume(testVolumeID)
	d.Bus = bus
	return d
}

// A scsi disk is found by its WWN link and checked by its wwid; a virtio-blk disk by serial.
func TestSysDevicesLookup(t *testing.T) {
	f := newFakeSys(t)
	scsi, virtio := testDisk(BusSCSI), testDisk(BusVirtioBlk)
	if scsi.WWN != "0x5a9b0c1d2e3f4a5b" || virtio.Serial != "ov5f8a9b0c1d2e3f4a5b" {
		t.Fatalf("%+v %+v", scsi, virtio)
	}
	if dev, err := f.devices.Lookup(scsi); dev != "" || err != nil {
		t.Fatalf("before attach: %q %v", dev, err)
	}
	sdb := f.disk("sdb", "wwn-0x5a9b0c1d2e3f4a5b", "device/wwid", "naa.5A9B0C1D2E3F4A5B")
	if dev, err := f.devices.Lookup(scsi); dev != sdb || err != nil {
		t.Fatalf("scsi: %q %v", dev, err)
	}
	vdb := f.disk("vdb", "virtio-ov5f8a9b0c1d2e3f4a5b", "serial", "ov5f8a9b0c1d2e3f4a5b")
	if dev, err := f.devices.Lookup(virtio); dev != vdb || err != nil {
		t.Fatalf("virtio: %q %v", dev, err)
	}
	// Unknown bus (volume health): either name.
	unknown := testDisk("")
	if dev, err := f.devices.Lookup(unknown); dev != sdb || err != nil {
		t.Fatalf("unknown bus: %q %v", dev, err)
	}
}

// A link whose device has another identity (a stale link, a reused name) is refused.
func TestSysDevicesRefuseAnotherDisk(t *testing.T) {
	f := newFakeSys(t)
	f.disk("sdb", "wwn-0x5a9b0c1d2e3f4a5b", "device/wwid", "naa.5000000000000001")
	if _, err := f.devices.Lookup(testDisk(BusSCSI)); !errors.Is(err, errWrongDevice) {
		t.Fatalf("wrong wwid: %v", err)
	}
	f.disk("vdb", "virtio-ov5f8a9b0c1d2e3f4a5b", "serial", "ov0000")
	if _, err := f.devices.Lookup(testDisk(BusVirtioBlk)); !errors.Is(err, errWrongDevice) {
		t.Fatalf("wrong serial: %v", err)
	}
	// No identity file to check: refused as well.
	if err := os.Remove(filepath.Join(f.sys, "block", "vdb", "serial")); err != nil {
		t.Fatal(err)
	}
	if _, err := f.devices.Lookup(testDisk(BusVirtioBlk)); !errors.Is(err, errWrongDevice) {
		t.Fatalf("no serial file: %v", err)
	}
}

// Find rescans the SCSI hosts once and waits for the disk; a disk that never comes is NOT_FOUND
// after the timeout.
func TestSysDevicesFindWaitsAndRescans(t *testing.T) {
	f := newFakeSys(t)
	go func() {
		time.Sleep(50 * time.Millisecond)
		f.disk("sdc", "wwn-0x5a9b0c1d2e3f4a5b", "device/wwid", "naa.5a9b0c1d2e3f4a5b")
	}()
	dev, err := f.devices.Find(context.Background(), testDisk(BusSCSI))
	if err != nil || !strings.HasSuffix(dev, "sdc") {
		t.Fatalf("%q %v", dev, err)
	}
	for _, h := range []string{"host0", "host1"} {
		if got := f.read(filepath.Join("sys", "class", "scsi_host", h, "scan")); got != "- - -" {
			t.Errorf("%s scan %q", h, got)
		}
	}
	f.devices.Timeout = 30 * time.Millisecond
	if _, err := f.devices.Find(context.Background(), testDisk(BusVirtioBlk)); !errors.Is(err, errNoDevice) {
		t.Fatalf("missing: %v", err)
	}
	if _, err := f.devices.Find(context.Background(), Disk{Bus: BusSCSI, Serial: "ov1"}); !errors.Is(err, errNoDevice) {
		t.Fatalf("scsi without wwn: %v", err)
	}
}

// Rescan re-reads a SCSI disk's size; virtio-blk has nothing to rescan.
func TestSysDevicesRescan(t *testing.T) {
	f := newFakeSys(t)
	f.write("sys/block/sdb/device/rescan", "")
	if err := f.devices.Rescan("/dev/sdb"); err != nil || f.read("sys/block/sdb/device/rescan") != "1" {
		t.Fatalf("%v %q", err, f.read("sys/block/sdb/device/rescan"))
	}
	if err := f.devices.Rescan("/dev/vdb"); err != nil {
		t.Fatal(err)
	}
}

func TestDiskFromContext(t *testing.T) {
	for _, tc := range []struct {
		pc   map[string]string
		want Disk
		bad  bool
	}{
		{pc: map[string]string{"wwn": "0x5ABC", "serial": "ov1", "bus": "scsi"}, want: Disk{WWN: "0x5abc", Serial: "ov1", Bus: BusSCSI}},
		{pc: map[string]string{"serial": "ov1", "bus": "virtio-blk"}, want: Disk{Serial: "ov1", Bus: BusVirtioBlk}},
		{pc: map[string]string{"wwn": "0x5abc"}, want: Disk{WWN: "0x5abc", Bus: BusSCSI}},
		{pc: map[string]string{"bus": "scsi"}, bad: true},
		{pc: nil, bad: true},
		{pc: map[string]string{"serial": "ov1", "bus": "ide"}, bad: true},
	} {
		got, err := diskFromContext(tc.pc)
		if tc.bad != (err != nil) || !tc.bad && got != tc.want {
			t.Errorf("%v: %+v %v", tc.pc, got, err)
		}
	}
}
