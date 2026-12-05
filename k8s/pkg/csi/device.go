package csi

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// Disk is how the node finds an attached volume: the publish_context of ControllerPublishVolume
// (the server's serial and WWN — design §6).
type Disk struct {
	WWN    string
	Serial string
	Bus    string
}

// Publish context keys (ControllerPublishVolume → NodeStageVolume, NodePublishVolume).
const (
	contextWWN    = "wwn"
	contextSerial = "serial"
)

// diskFromContext reads the publish_context; a disk needs a WWN (scsi) or a serial.
func diskFromContext(pc map[string]string) (Disk, error) {
	d := Disk{WWN: strings.ToLower(pc[contextWWN]), Serial: pc[contextSerial], Bus: pc[contextBus]}
	if d.Bus == "" {
		d.Bus = BusSCSI
	}
	if d.Bus != BusSCSI && d.Bus != BusVirtioBlk {
		return Disk{}, fmt.Errorf("publish_context bus %q: use scsi or virtio-blk", d.Bus)
	}
	if d.WWN == "" && d.Serial == "" {
		return Disk{}, errors.New("publish_context has no wwn or serial (the volume is not attached by this driver)")
	}
	return d, nil
}

// diskOfVolume is the disk the server gives a volume attached without an explicit serial and WWN —
// how the controller attaches (naming, design §6). The bus is unknown: both names are looked up.
func diskOfVolume(volumeID string) (Disk, bool) {
	wwn, err := naming.WWN(volumeID)
	if err != nil {
		return Disk{}, false
	}
	serial, _ := naming.Serial(volumeID)
	return Disk{WWN: strings.ToLower(wwn), Serial: serial}, true
}

// Devices finds attached disks in the guest: SysDevices on a node, a fake in tests.
type Devices interface {
	// Find waits until the disk's device appears (rescanning the SCSI hosts once), checks that the
	// device has the disk's identity and returns its path (/dev/sdX, /dev/vdX).
	Find(ctx context.Context, d Disk) (string, error)
	// Lookup is Find without waiting or rescanning: "" when the device is not there.
	Lookup(d Disk) (string, error)
	// Rescan asks the kernel to re-read a device's size (after an expansion).
	Rescan(device string) error
}

// errNoDevice is a disk that did not appear; errWrongDevice one whose identity does not match.
var (
	errNoDevice    = errors.New("disk not found")
	errWrongDevice = errors.New("device identity mismatch")
)

// SysDevices finds disks under /dev/disk/by-id (udev's wwn-0x… and virtio-<serial> links) and checks
// them in /sys (design §8.4). The roots are fields so tests use a temporary tree.
type SysDevices struct {
	// ByID is /dev/disk/by-id.
	ByID string
	// Sys is /sys.
	Sys string
	// Timeout bounds Find (60 s on a node); Poll is its interval.
	Timeout time.Duration
	Poll    time.Duration
}

// NewSysDevices is SysDevices on the real /dev and /sys.
func NewSysDevices() *SysDevices {
	return &SysDevices{ByID: "/dev/disk/by-id", Sys: "/sys", Timeout: 60 * time.Second, Poll: 250 * time.Millisecond}
}

// links are the by-id names of a disk: a scsi disk by WWN, a virtio-blk disk by serial; an unknown
// bus tries both.
func (d Disk) links() []string {
	var out []string
	if d.WWN != "" && d.Bus != BusVirtioBlk {
		out = append(out, "wwn-"+d.WWN)
	}
	if d.Serial != "" && d.Bus != BusSCSI {
		out = append(out, "virtio-"+d.Serial)
	}
	return out
}

func (d Disk) String() string {
	if d.Bus == BusVirtioBlk || d.WWN == "" {
		return "serial " + d.Serial
	}
	return "wwn " + d.WWN
}

// Find waits for the disk (Timeout, or the context's deadline when sooner).
func (s *SysDevices) Find(ctx context.Context, d Disk) (string, error) {
	if len(d.links()) == 0 {
		return "", fmt.Errorf("%w: no wwn or serial for bus %s", errNoDevice, d.Bus)
	}
	ctx, cancel := context.WithTimeout(ctx, s.Timeout)
	defer cancel()
	rescanned := false
	for {
		dev, err := s.Lookup(d)
		if err != nil || dev != "" {
			return dev, err
		}
		if !rescanned {
			// A LUN hot-plugged on virtio-scsi normally shows up by itself; a rescan catches a
			// missed event (rescan-scsi-bus).
			s.rescanHosts()
			rescanned = true
		}
		select {
		case <-ctx.Done():
			return "", fmt.Errorf("%w: %s did not appear in %s (%v)", errNoDevice, d, s.ByID, ctx.Err())
		case <-time.After(s.Poll):
		}
	}
}

// Lookup resolves the disk's by-id link and checks the device's identity in /sys: a scsi disk's
// wwid is naa.<WWN>, a virtio-blk disk's serial the serial. A device that is not the disk — a stale
// link, a reused name — is refused rather than mounted.
func (s *SysDevices) Lookup(d Disk) (string, error) {
	for _, name := range d.links() {
		dev, err := filepath.EvalSymlinks(filepath.Join(s.ByID, name))
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return "", err
		}
		if err := s.checkIdentity(name, dev, d); err != nil {
			return "", err
		}
		return dev, nil
	}
	return "", nil
}

func (s *SysDevices) checkIdentity(link, dev string, d Disk) error {
	block := filepath.Join(s.Sys, "block", filepath.Base(dev))
	var file, want string
	if strings.HasPrefix(link, "wwn-") {
		file, want = filepath.Join(block, "device", "wwid"), "naa."+strings.TrimPrefix(d.WWN, "0x")
	} else {
		file, want = filepath.Join(block, "serial"), d.Serial
	}
	raw, err := os.ReadFile(file)
	if err != nil {
		return fmt.Errorf("%w: %s → %s: %v", errWrongDevice, link, dev, err)
	}
	if got := strings.ToLower(strings.TrimSpace(string(raw))); got != strings.ToLower(want) {
		return fmt.Errorf("%w: %s → %s has %s %q, want %q", errWrongDevice, link, dev, filepath.Base(file), got, want)
	}
	return nil
}

// rescanHosts asks every SCSI host to scan all channels, targets and LUNs.
func (s *SysDevices) rescanHosts() {
	hosts, _ := filepath.Glob(filepath.Join(s.Sys, "class", "scsi_host", "host*", "scan"))
	for _, h := range hosts {
		_ = os.WriteFile(h, []byte("- - -"), 0o200)
	}
}

// Rescan re-reads a SCSI disk's capacity (/sys/block/<dev>/device/rescan); a virtio-blk disk has no
// such file and sees its new size by itself.
func (s *SysDevices) Rescan(device string) error {
	f := filepath.Join(s.Sys, "block", filepath.Base(device), "device", "rescan")
	if _, err := os.Stat(f); errors.Is(err, os.ErrNotExist) {
		return nil
	}
	return os.WriteFile(f, []byte("1"), 0o200)
}
