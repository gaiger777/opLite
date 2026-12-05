package orbclient

import (
	"encoding/json"
	"os"
	"reflect"
	"strings"
	"testing"
)

// The endpoints and fields this client uses must exist in the server's OpenAPI document — a renamed
// field or path fails here, not in a cluster. Every JSON field of the client's types is looked up in
// the schema it reads or sends (also inside oneOf branches and nested objects).
//
// ORBIVISOR_OPENAPI is the document: `cargo run -p orbivisor-api --bin orbivisor-api-openapi > openapi.json`.

// endpoints are the (method, path) the client calls.
var endpoints = [][2]string{
	{"get", "/cluster/ca"},
	{"get", "/cluster/features"},
	{"get", "/version"},
	{"get", "/tasks/{key}"},
	{"get", "/volumes"},
	{"post", "/volumes"},
	{"get", "/volumes/{key}"},
	{"delete", "/volumes/{key}"},
	{"post", "/volumes/{key}/resize"},
	{"post", "/vms/{key}/disks"},
	{"delete", "/vms/{key}/disks/{volume}"},
	{"get", "/vms"},
	{"get", "/vms/{key}"},
	{"get", "/storage-pools/{key}"},
	{"get", "/volume-snapshots"},
	{"post", "/volume-snapshots"},
	{"get", "/volume-snapshots/{key}"},
	{"delete", "/volume-snapshots/{key}"},
}

// labelLists are the lists the client filters by label.
var labelLists = []string{"/volumes", "/volume-snapshots", "/vms"}

// schemas pairs the client's types with the OpenAPI schema each one reads or sends.
var schemas = []struct {
	v      any
	schema string
}{
	{Volume{}, "Resource_VolumeSpec_VolumeStatus"},
	{CreateVolumeRequest{}, "CreateVolumeRequest"},
	{VolumeSnapshot{}, "Resource_VolumeSnapshotSpec_VolumeSnapshotStatus"},
	{CreateSnapshotRequest{}, "CreateVolumeSnapshotRequest"},
	{AttachRequest{}, "AttachDiskRequest"},
	{DiskChange{}, "DiskChange"},
	{VM{}, "Resource_VmSpec_VmStatus"},
	{Pool{}, "Resource_StoragePoolSpec_StoragePoolStatus"},
	{Task{}, "Resource_TaskSpec_TaskStatus"},
	{ClusterFeatures{}, "ClusterFeatures"},
	{Error{}, "ErrorBody"},
}

type openapi struct {
	Paths      map[string]map[string]map[string]any `json:"paths"`
	Components struct {
		Schemas map[string]map[string]any `json:"schemas"`
	} `json:"components"`
}

func loadOpenAPI(t *testing.T) *openapi {
	file := os.Getenv("ORBIVISOR_OPENAPI")
	if file == "" {
		t.Skip("ORBIVISOR_OPENAPI is not set (cargo run -p orbivisor-api --bin orbivisor-api-openapi > openapi.json)")
	}
	raw, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	var doc openapi
	if err := json.Unmarshal(raw, &doc); err != nil {
		t.Fatal(err)
	}
	return &doc
}

func TestClientMatchesTheOpenAPI(t *testing.T) {
	doc := loadOpenAPI(t)
	for _, e := range endpoints {
		if doc.Paths[e[1]][e[0]] == nil {
			t.Errorf("no %s %s in the OpenAPI", strings.ToUpper(e[0]), e[1])
		}
	}
	for _, p := range labelLists {
		op := doc.Paths[p]["get"]
		found := false
		params, _ := op["parameters"].([]any)
		for _, x := range params {
			if m, _ := x.(map[string]any); m["name"] == "label" && m["in"] == "query" {
				found = true
			}
		}
		if !found {
			t.Errorf("GET %s has no ?label= filter", p)
		}
	}
	for _, s := range schemas {
		root, ok := doc.Components.Schemas[s.schema]
		if !ok {
			t.Errorf("no schema %s", s.schema)
			continue
		}
		for _, missing := range doc.missing(reflect.TypeOf(s.v), root, reflect.TypeOf(s.v).Name()) {
			t.Errorf("%s: field %s is not in the server schema %s", reflect.TypeOf(s.v).Name(), missing, s.schema)
		}
	}
}

// resolve follows $ref and a nullable oneOf [{$ref}, {type: null}].
func (d *openapi) resolve(s map[string]any) map[string]any {
	for s != nil {
		if ref, ok := s["$ref"].(string); ok {
			s = d.Components.Schemas[strings.TrimPrefix(ref, "#/components/schemas/")]
			continue
		}
		return s
	}
	return nil
}

// branches are the object schemas s stands for: itself and its oneOf/anyOf/allOf branches.
func (d *openapi) branches(s map[string]any) []map[string]any {
	s = d.resolve(s)
	if s == nil {
		return nil
	}
	out := []map[string]any{s}
	for _, k := range []string{"oneOf", "anyOf", "allOf"} {
		list, _ := s[k].([]any)
		for _, b := range list {
			if m, ok := b.(map[string]any); ok {
				out = append(out, d.branches(m)...)
			}
		}
	}
	return out
}

// property is the schema of property name in any branch of s.
func (d *openapi) property(s map[string]any, name string) (map[string]any, bool) {
	for _, b := range d.branches(s) {
		props, _ := b["properties"].(map[string]any)
		if p, ok := props[name].(map[string]any); ok {
			return p, true
		}
	}
	return nil, false
}

// missing lists the JSON fields of t (recursively into structs) that s does not have.
func (d *openapi) missing(t reflect.Type, s map[string]any, at string) []string {
	for t.Kind() == reflect.Pointer || t.Kind() == reflect.Slice {
		t = t.Elem()
		if s != nil {
			if items, ok := d.resolve(s)["items"].(map[string]any); ok {
				s = items
			}
		}
	}
	if t.Kind() != reflect.Struct {
		return nil
	}
	var out []string
	for i := 0; i < t.NumField(); i++ {
		f := t.Field(i)
		name := strings.Split(f.Tag.Get("json"), ",")[0]
		if name == "" || name == "-" {
			continue
		}
		p, ok := d.property(s, name)
		if !ok {
			out = append(out, at+"."+name)
			continue
		}
		out = append(out, d.missing(f.Type, p, at+"."+name)...)
	}
	return out
}
