package resources

import (
	"context"
	"testing"
)

// Plan 94: GPU pools and node groups are resources, and a VM declares its GPU requests, move policy
// and node group placement.
func TestGpuKindsAndVmGpuFields(t *testing.T) {
	fieldsOf := func(k *Kind) map[string]Field {
		m := map[string]Field{}
		for _, f := range k.Fields {
			m[f.Name] = f
		}
		return m
	}
	want := map[string]map[string]FieldType{
		"gpu_pool": {
			"mode": String, "select": Dynamic, "devices": Dynamic, "vgpu_types": StringList,
			"mig_layout": StringList, "allowed_folders": StringList, "description": String, "enabled": Bool,
		},
		"node_group": {
			"nodes": StringList, "selector": String, "auto_gpu": Dynamic, "reserve": Dynamic,
			"description": String, "metadata": StringMap, "ha_reserve": Dynamic,
		},
	}
	manifest := map[string]string{"gpu_pool": "GpuPool", "node_group": "NodeGroup"}
	for name, fields := range want {
		k := KindByType(name)
		if k == nil {
			t.Fatalf("no %s kind", name)
		}
		if k.Manifest != manifest[name] || k.Folder || k.State || k.NoName {
			t.Errorf("%s: manifest %q folder %v state %v noName %v", name, k.Manifest, k.Folder, k.State, k.NoName)
		}
		got := fieldsOf(k)
		if len(got) != len(fields) {
			t.Errorf("%s: %d fields, want %d", name, len(got), len(fields))
		}
		for f, ty := range fields {
			if got[f].Type != ty || got[f].Replace {
				t.Errorf("%s.%s: %v replace %v, want %v in place", name, f, got[f].Type, got[f].Replace, ty)
			}
		}
		if d := Schema(k).ValidateImplementation(context.Background()); d.HasError() {
			t.Errorf("%s: %v", name, d)
		}
	}
	if !fieldsOf(KindByType("gpu_pool"))["mode"].Required {
		t.Error("gpu_pool.mode is not required")
	}
	vm := fieldsOf(KindByType("vm"))
	for f, ty := range map[string]FieldType{"gpus": Dynamic, "gpu_policy": String, "gpu_guest_metrics": Bool, "placement": Dynamic} {
		if vm[f].Type != ty || vm[f].Required || vm[f].Replace {
			t.Errorf("vm.%s: %v required %v replace %v", f, vm[f].Type, vm[f].Required, vm[f].Replace)
		}
	}
}

// Import keeps a VM's GPU requests and node group placement as the server has them (the server leaves out
// count 1, display false and pin hard, so the imported configuration is the minimal one).
func TestMinimalImportKeepsGpus(t *testing.T) {
	spec := decode(t, `{"cpu":{"cores":4},"gpus":[{"pool":"a100","profile":"A100-3-20C","count":2},{"pool":"t4"}],"gpu_policy":"restart","placement":{"pinned":false,"node_group":"gpu","mode":"soft"}}`).(map[string]any)
	got := encode(t, minimal(KindByType("vm"), spec))
	want := `{"cpu":{"cores":4},"gpu_policy":"restart","gpus":[{"count":2,"pool":"a100","profile":"A100-3-20C"},{"pool":"t4"}],"placement":{"mode":"soft","node_group":"gpu"}}`
	if got != want {
		t.Fatalf("\n got %s\nwant %s", got, want)
	}
}
