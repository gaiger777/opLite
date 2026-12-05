//go:build !linux && !darwin

package csi

import "errors"

// fsStats is statfs of the file system mounted at path (Linux; darwin for tests).
func fsStats(string) (VolumeStats, error) {
	return VolumeStats{}, errors.New("file system stats are not supported on this platform")
}
