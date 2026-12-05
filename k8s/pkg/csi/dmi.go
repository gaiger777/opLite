package csi

import (
	"encoding/hex"
	"fmt"
	"os"
	"strings"
)

// DMIProductUUID is where a guest reads its SMBIOS system UUID — the Orbivisor VM id (plan 88-1).
const DMIProductUUID = "/sys/class/dmi/id/product_uuid"

// DMI reads the VM id the node plugin reports as its CSI node id (design §6): SysDMI on a node,
// a fake in tests.
type DMI interface {
	ProductUUID() (string, error)
}

// SysDMI reads the product UUID file (DMIProductUUID).
type SysDMI struct {
	Path string
}

// ProductUUID is the file's UUID in lowercase. A missing, empty or malformed value is an error:
// there is no fallback (product_serial or the host name) — reporting a wrong node would attach
// volumes to another VM.
func (s SysDMI) ProductUUID() (string, error) {
	raw, err := os.ReadFile(s.Path)
	if err != nil {
		return "", fmt.Errorf("reading the VM id: %w", err)
	}
	id := strings.ToLower(strings.TrimSpace(string(raw)))
	if !isUUID(id) {
		return "", fmt.Errorf("%s holds %q, not a VM id (UUID)", s.Path, id)
	}
	return id, nil
}

// isUUID reports whether s is a UUID in the 8-4-4-4-12 hex form.
func isUUID(s string) bool {
	if len(s) != 36 {
		return false
	}
	for _, i := range []int{8, 13, 18, 23} {
		if s[i] != '-' {
			return false
		}
	}
	_, err := hex.DecodeString(strings.ReplaceAll(s, "-", ""))
	return err == nil
}
