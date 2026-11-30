package resources

import (
	"strings"
	"testing"

	"github.com/hashicorp/terraform-plugin-framework/diag"
	"github.com/hashicorp/terraform-plugin-framework/path"

	"github.com/gaiger777/opLite/terraform/internal/client"
)

// Lowering or removing a backup lock policy (plan 78) is blocked by the server's plan
// (`lock_policy_decrease`); at `terraform plan` time it is an error on the attribute, not a warning.
func TestLockPolicyDecreaseIsAPlanErrorOnTheAttribute(t *testing.T) {
	k := KindByType("backup_store")
	if k == nil {
		t.Fatal("no backup_store kind")
	}
	found := false
	for _, f := range k.Fields {
		if f.Name == "immutability" {
			found = f.Type == Dynamic && !f.Replace && !f.Required
		}
	}
	if !found {
		t.Fatal("backup_store has no optional in-place `immutability` attribute")
	}
	plan := &client.Plan{Steps: []client.Step{{
		Kind: "BackupStore", Name: "st", Action: "blocked",
		Problems: []client.Problem{{
			Code:    "lock_policy_decrease",
			Message: `BackupStore "st": the backup lock policy only grows: 30 days cannot become 7`,
			Path:    "immutability",
			Level:   "error",
		}},
	}}}
	d := planDiagnostics(k, plan, true)
	if !d.HasError() || len(d) != 1 {
		t.Fatalf("want one error, got %v", d)
	}
	withPath, ok := d[0].(diag.DiagnosticWithPath)
	if !ok || !withPath.Path().Equal(path.Root("immutability")) {
		t.Fatalf("the error is not on `immutability`: %v", d[0])
	}
	if !strings.Contains(d[0].Summary(), "lock_policy_decrease") || !strings.Contains(d[0].Detail(), "only grows") {
		t.Fatalf("summary/detail: %q / %q", d[0].Summary(), d[0].Detail())
	}
}
