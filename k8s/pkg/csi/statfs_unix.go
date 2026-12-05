//go:build linux || darwin

package csi

import "syscall"

// fsStats is statfs of the file system mounted at path.
func fsStats(path string) (VolumeStats, error) {
	var st syscall.Statfs_t
	if err := syscall.Statfs(path, &st); err != nil {
		return VolumeStats{}, err
	}
	bsize := int64(st.Bsize)
	s := VolumeStats{
		TotalBytes:     int64(st.Blocks) * bsize,
		AvailableBytes: int64(st.Bavail) * bsize,
		UsedBytes:      (int64(st.Blocks) - int64(st.Bfree)) * bsize,
		TotalInodes:    int64(st.Files),
		FreeInodes:     int64(st.Ffree),
	}
	s.UsedInodes = s.TotalInodes - s.FreeInodes
	return s, nil
}
