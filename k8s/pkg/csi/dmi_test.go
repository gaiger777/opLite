package csi

import (
	"os"
	"path/filepath"
	"testing"
)

func TestSysDMI(t *testing.T) {
	dir := t.TempDir()
	for _, tc := range []struct {
		content, want string
	}{
		{"0193A1B2-C3D4-7E5F-8A9B-0C1D2E3F4A5B\n", "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b"},
		{"", ""},
		{"Not Settable", ""},
		{"0193a1b2c3d47e5f8a9b0c1d2e3f4a5b", ""},
	} {
		p := filepath.Join(dir, "product_uuid")
		if err := os.WriteFile(p, []byte(tc.content), 0o600); err != nil {
			t.Fatal(err)
		}
		got, err := SysDMI{Path: p}.ProductUUID()
		if tc.want == "" && err == nil || tc.want != "" && got != tc.want {
			t.Errorf("%q: %q %v", tc.content, got, err)
		}
	}
	if _, err := (SysDMI{Path: filepath.Join(dir, "missing")}).ProductUUID(); err == nil {
		t.Error("missing file")
	}
}
