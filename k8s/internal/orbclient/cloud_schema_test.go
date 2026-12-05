package orbclient

import (
	"reflect"
	"strings"
	"testing"
)

// The CCM's endpoints and types (cloud.go) against the OpenAPI, like TestClientMatchesTheOpenAPI.
func TestCloudClientMatchesTheOpenAPI(t *testing.T) {
	doc := loadOpenAPI(t)
	for _, e := range [][2]string{
		{"get", "/nodes"},
		{"get", "/floating-ips"},
		{"get", "/vms/{key}/guest"},
		{"post", "/load-balancers"},
		{"get", "/load-balancers/{key}"},
		{"patch", "/load-balancers/{key}"},
		{"delete", "/load-balancers/{key}"},
		{"get", "/folders"},
	} {
		if doc.Paths[e[1]][e[0]] == nil {
			t.Errorf("no %s %s in the OpenAPI", strings.ToUpper(e[0]), e[1])
		}
	}
	for _, s := range []struct {
		v      any
		schema string
	}{
		{Instance{}, "Resource_VmSpec_VmStatus"},
		{Node{}, "Resource_NodeSpec_NodeStatus"},
		{FloatingIP{}, "FloatingIpView"},
		{GuestInfo{}, "GuestInfoResponse"},
		{LoadBalancer{}, "LoadBalancerView"},
		{LoadBalancer{}, "Resource_LoadBalancerSpec_LoadBalancerStatus"},
		{CreateLoadBalancerRequest{}, "CreateLoadBalancer"},
		{LoadBalancerPatch{}, "LoadBalancerPatch"},
		{Folder{}, "Resource_FolderSpec_FolderStatus"},
	} {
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
