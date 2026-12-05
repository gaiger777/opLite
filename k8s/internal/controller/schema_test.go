package controller

import (
	"encoding/json"
	"os"
	"reflect"
	"strings"
	"testing"
)

// The provider's own API calls and fields must exist in the server's OpenAPI document (ORBIVISOR_OPENAPI,
// as orbclient's schema test): a renamed path or field fails here, not in a cluster.

var providerEndpoints = [][2]string{
	{"post", "/vms/{key}/clone"},
	{"post", "/vms/{key}/actions/{action}"},
	{"delete", "/vms/{key}"},
	{"get", "/vms/{key}/guest"},
	{"get", "/nodes"},
	{"get", "/folders"},
	{"post", "/folders"},
	{"delete", "/folders/{id}"},
	{"post", "/load-balancers"},
	{"get", "/load-balancers/{key}"},
	{"patch", "/load-balancers/{key}"},
	{"delete", "/load-balancers/{key}"},
	{"get", "/tasks/{key}"},
}

var providerSchemas = []struct {
	v      any
	schema string
}{
	{vm{}, "Resource_VmSpec_VmStatus"},
	{cloneRequest{}, "CloneRequest"},
	{node{}, "Resource_NodeSpec_NodeStatus"},
	{folder{}, "Resource_FolderSpec_FolderStatus"},
	// Also the POST /load-balancers body (CreateLoadBalancer: name, labels, the same spec; no id).
	{loadBalancer{}, "Resource_LoadBalancerSpec_LoadBalancerStatus"},
	{lbPatch{}, "LoadBalancerPatch"},
	{guestInfo{}, "GuestInfoResponse"},
}

type openapiDoc struct {
	Paths      map[string]map[string]any `json:"paths"`
	Components struct {
		Schemas map[string]map[string]any `json:"schemas"`
	} `json:"components"`
}

func TestProviderMatchesTheOpenAPI(t *testing.T) {
	file := os.Getenv("ORBIVISOR_OPENAPI")
	if file == "" {
		t.Skip("ORBIVISOR_OPENAPI is not set")
	}
	raw, err := os.ReadFile(file)
	if err != nil {
		t.Fatal(err)
	}
	var d openapiDoc
	if err := json.Unmarshal(raw, &d); err != nil {
		t.Fatal(err)
	}
	for _, e := range providerEndpoints {
		if d.Paths[e[1]][e[0]] == nil {
			t.Errorf("no %s %s in the OpenAPI", strings.ToUpper(e[0]), e[1])
		}
	}
	for _, s := range providerSchemas {
		root, ok := d.Components.Schemas[s.schema]
		if !ok {
			t.Errorf("no schema %s", s.schema)
			continue
		}
		ty := reflect.TypeOf(s.v)
		for _, m := range d.missing(ty, root, ty.Name()) {
			t.Errorf("%s: field %s is not in the server schema %s", ty.Name(), m, s.schema)
		}
	}
}

func (d *openapiDoc) resolve(s map[string]any) map[string]any {
	for s != nil {
		ref, ok := s["$ref"].(string)
		if !ok {
			return s
		}
		s = d.Components.Schemas[strings.TrimPrefix(ref, "#/components/schemas/")]
	}
	return nil
}

// branches are s and its oneOf/anyOf/allOf branches.
func (d *openapiDoc) branches(s map[string]any) []map[string]any {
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

func (d *openapiDoc) property(s map[string]any, name string) (map[string]any, bool) {
	for _, b := range d.branches(s) {
		props, _ := b["properties"].(map[string]any)
		if p, ok := props[name].(map[string]any); ok {
			return p, true
		}
	}
	return nil, false
}

// missing lists the JSON fields of t (recursively) that schema s does not have.
func (d *openapiDoc) missing(t reflect.Type, s map[string]any, at string) []string {
	for t.Kind() == reflect.Pointer || t.Kind() == reflect.Slice {
		t = t.Elem()
		for _, b := range d.branches(s) {
			if items, ok := b["items"].(map[string]any); ok {
				s = items
				break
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
