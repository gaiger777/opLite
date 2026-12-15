package resources

import (
	"context"
	"testing"
)

// Plan 107: network zones are a root resource; the backing replaces the zone, the rest changes in place.
func TestNetworkZoneKind(t *testing.T) {
	k := KindByType("network_zone")
	if k == nil {
		t.Fatal("no network_zone kind")
	}
	if k.Manifest != "NetworkZone" || k.Folder || k.State || k.NoName {
		t.Errorf("manifest %q folder %v state %v noName %v", k.Manifest, k.Folder, k.State, k.NoName)
	}
	want := map[string]struct {
		ty       FieldType
		required bool
		replace  bool
	}{
		"backing":     {Dynamic, true, true},
		"description": {String, false, false},
		"mtu":         {Int, false, false},
		"tags":        {Dynamic, false, false},
	}
	if len(k.Fields) != len(want) {
		t.Errorf("%d fields, want %d", len(k.Fields), len(want))
	}
	for _, f := range k.Fields {
		w, ok := want[f.Name]
		if !ok || f.Type != w.ty || f.Required != w.required || f.Replace != w.replace {
			t.Errorf("%s: %v required %v replace %v", f.Name, f.Type, f.Required, f.Replace)
		}
	}
	if d := Schema(k).ValidateImplementation(context.Background()); d.HasError() {
		t.Errorf("%v", d)
	}
	if got := k.Key("tenants", "", map[string]any{"backing": map[string]any{"kind": "vxlan"}}); got != "tenants" {
		t.Errorf("key %q", got)
	}
}
