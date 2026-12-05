package csi

import (
	"fmt"
	"io"
	"os"

	mount "k8s.io/mount-utils"
	utilexec "k8s.io/utils/exec"
)

// Mounter mounts, formats and grows file systems on the node: k8s.io/mount-utils on a node
// (NewMounter), a fake in tests. Mounts — List, IsLikelyNotMountPoint, GetMountRefs, bind mounts,
// Unmount — are mount.Interface's.
type Mounter interface {
	mount.Interface
	// FormatAndMount mounts device on target with fsType, making the file system first only when
	// the device has none (an existing one is never formatted over).
	FormatAndMount(device, target, fsType string, options []string) error
	// Resize grows the file system of device, mounted at path, to the device's size.
	Resize(device, path string) error
}

// formatOptions are the mkfs options: no discard pass over a fresh thin volume (design §8.4).
var formatOptions = map[string][]string{
	"ext4": {"-E", "nodiscard"},
	"xfs":  {"-K"},
}

// realMounter is SafeFormatAndMount (blkid, mkfs.*, fsck, mount) and ResizeFs (resize2fs,
// xfs_growfs) — the tools of the node image.
type realMounter struct {
	*mount.SafeFormatAndMount
}

// NewMounter is the node's mounter (Linux).
func NewMounter() Mounter {
	return newMounter(mount.New(""), utilexec.New())
}

func newMounter(m mount.Interface, exec utilexec.Interface) Mounter {
	return realMounter{mount.NewSafeFormatAndMount(m, exec)}
}

func (m realMounter) FormatAndMount(device, target, fsType string, options []string) error {
	return m.FormatAndMountSensitiveWithFormatOptions(device, target, fsType, options, nil, formatOptions[fsType])
}

func (m realMounter) Resize(device, path string) error {
	_, err := mount.NewResizeFs(m.Exec).Resize(device, path)
	return err
}

// VolumeStats is a mounted file system's usage (statfs).
type VolumeStats struct {
	TotalBytes, AvailableBytes, UsedBytes int64
	TotalInodes, FreeInodes, UsedInodes   int64
}

// deviceSize is the size of a block device (or a file standing in for one in tests).
func deviceSize(path string) (int64, error) {
	f, err := os.Open(path)
	if err != nil {
		return 0, err
	}
	defer f.Close()
	size, err := f.Seek(0, io.SeekEnd)
	if err != nil {
		return 0, fmt.Errorf("size of %s: %w", path, err)
	}
	return size, nil
}
