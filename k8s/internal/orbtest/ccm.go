package orbtest

import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/gaiger777/opLite/k8s/internal/naming"
)

// ccmRoles are the roles `orbivisorctl k8s credentials` gives the CCM (crates/orbivisorctl/src/k8s.rs).
var ccmRoles = map[string][]string{
	"k8s-lb":           {"network.config", "system.read"},
	"k8s-assign":       {"network.assign", "system.read"},
	"k8s-cluster-read": {"cluster.read", "system.read"},
}

// NewCCMToken makes the CCM user and fenced token `orbivisorctl k8s credentials … --network <networks>
// --lb-network <lbFolder>` makes (plan 88-8): network.config on the cluster's VM folder (node VMs as
// load balancer members) and on the network folder lbFolder (an id), network.assign on the networks,
// cluster.read at the root (the nodes' zones). The user is k8s-<cluster>-ccm-lb (NewCredentials made
// k8s-<cluster>-ccm with the older read-only grants).
func (s *Server) NewCCMToken(t testing.TB, c *Credentials, lbFolder string, networks ...string) string {
	t.Helper()
	ctx := context.Background()
	a := s.Admin
	roleIDs := map[string]string{}
	var have struct {
		Items []struct{ ID, Name string } `json:"items"`
	}
	must(t, a.Get(ctx, "/access-roles", nil, &have))
	for _, r := range have.Items {
		roleIDs[r.Name] = r.ID
	}
	for name, privs := range ccmRoles {
		if roleIDs[name] != "" {
			continue
		}
		var created struct{ ID string }
		must(t, a.Send(ctx, "POST", "/access-roles", map[string]any{"name": name, "privileges": privs}, &created))
		roleIDs[name] = created.ID
	}
	grants := []grant{
		{"k8s-lb", map[string]any{"type": "folder", "id": c.Folder}},
		{"k8s-lb", map[string]any{"type": "folder", "id": lbFolder}},
		{"k8s-cluster-read", map[string]any{"type": "root"}},
	}
	for _, n := range networks {
		var net struct{ ID string }
		must(t, a.Get(ctx, "/networks/"+n, nil, &net))
		grants = append(grants, grant{"k8s-assign", map[string]any{"type": "object", "kind": "network", "id": net.ID}})
	}
	name := "k8s-" + c.Cluster + "-ccm-lb"
	var user struct{ ID string }
	must(t, a.Send(ctx, "POST", "/users", map[string]any{
		"name": name, "password": strings.Repeat("p", 12) + name, "role": "none",
	}, &user))
	privs := map[string]bool{}
	var targets []map[string]any
	for _, g := range grants {
		must(t, a.Send(ctx, "POST", "/grants", map[string]any{
			"principal": map[string]any{"type": "user", "id": user.ID},
			"role":      map[string]any{"type": "custom", "id": roleIDs[g.role]},
			"target":    g.target,
		}, nil))
		for _, p := range ccmRoles[g.role] {
			privs[p] = true
		}
		targets = append(targets, g.target)
	}
	var list []string
	for p := range privs {
		list = append(list, p)
	}
	var tok struct {
		Secret string `json:"secret"`
	}
	must(t, a.Send(ctx, "POST", "/tokens", map[string]any{
		"name":       name,
		"user":       user.ID,
		"expires_at": time.Now().Add(24 * time.Hour).Unix(),
		"scope": map[string]any{
			"privileges": list,
			"targets":    targets,
			"fence":      naming.ClusterSelector(c.Cluster),
		},
	}, &tok))
	return tok.Secret
}
