package orbtest

import (
	"context"
	"fmt"
	"testing"
	"time"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// Grant is one extra grant of a component user: a custom role (made when missing) with these
// privileges on a target (GrantTarget JSON: {"type": "root"}, {"type": "object", "kind": "vm", "id": …}).
type Grant struct {
	Role       string
	Privileges []string
	Target     map[string]any
}

// ObjectTarget is the grant target of one object.
func ObjectTarget(kind, id string) map[string]any {
	return map[string]any{"type": "object", "kind": kind, "id": id}
}

// RootTarget is the root grant target.
func RootTarget() map[string]any { return map[string]any{"type": "root"} }

// ExtendCAPI gives the cluster's CAPI user the extra grants `k8s credentials` makes for templates,
// networks and the load balancer network folder (NewCredentials leaves them out) and replaces
// c.CAPI with a new fenced token whose scope covers all the user's grants (a token's scope is fixed
// when it is made).
func (s *Server) ExtendCAPI(t testing.TB, c *Credentials, extra ...Grant) {
	t.Helper()
	ctx := context.Background()
	a := s.Admin
	name := "k8s-" + c.Cluster + "-capi"
	var users struct {
		Items []struct{ ID, Name string } `json:"items"`
	}
	must(t, a.Get(ctx, "/users", nil, &users))
	user := ""
	for _, u := range users.Items {
		if u.Name == name {
			user = u.ID
		}
	}
	if user == "" {
		t.Fatalf("no user %s", name)
	}
	var roles struct {
		Items []struct {
			ID         string   `json:"id"`
			Name       string   `json:"name"`
			Privileges []string `json:"privileges"`
		} `json:"items"`
	}
	must(t, a.Get(ctx, "/access-roles", nil, &roles))
	roleID := map[string]string{}
	privsOf := map[string][]string{}
	for _, r := range roles.Items {
		roleID[r.Name] = r.ID
		privsOf[r.ID] = r.Privileges
	}
	for _, g := range extra {
		if roleID[g.Role] == "" {
			var created struct{ ID string }
			must(t, a.Send(ctx, "POST", "/access-roles", map[string]any{"name": g.Role, "privileges": g.Privileges}, &created))
			roleID[g.Role] = created.ID
			privsOf[created.ID] = g.Privileges
		}
		must(t, a.Send(ctx, "POST", "/grants", map[string]any{
			"principal": map[string]any{"type": "user", "id": user},
			"role":      map[string]any{"type": "custom", "id": roleID[g.Role]},
			"target":    g.Target,
		}, nil))
	}
	var grants struct {
		Items []struct {
			Spec struct {
				Principal struct{ ID string } `json:"principal"`
				Role      struct{ ID string } `json:"role"`
				Target    map[string]any      `json:"target"`
			} `json:"spec"`
		} `json:"items"`
	}
	must(t, a.Get(ctx, "/grants", nil, &grants))
	privs := map[string]bool{}
	var targets []map[string]any
	for _, g := range grants.Items {
		if g.Spec.Principal.ID != user {
			continue
		}
		for _, p := range privsOf[g.Spec.Role.ID] {
			privs[p] = true
		}
		targets = append(targets, g.Spec.Target)
	}
	var list []string
	for p := range privs {
		list = append(list, p)
	}
	var tok struct {
		Secret string `json:"secret"`
	}
	must(t, a.Send(ctx, "POST", "/tokens", map[string]any{
		"name":       fmt.Sprintf("%s-%d", name, time.Now().UnixNano()),
		"user":       user,
		"expires_at": time.Now().Add(24 * time.Hour).Unix(),
		"scope": map[string]any{
			"privileges": list,
			"targets":    targets,
			"fence":      naming.ClusterSelector(c.Cluster),
		},
	}, &tok))
	c.CAPI = tok.Secret
}
