// Package orbtest runs orbivisor-devserver (fake hypervisor, in-memory storage — plan 73 §10.3) as a
// child process for the Kubernetes components' tests and makes the per-cluster fenced tokens
// `orbivisorctl k8s credentials` makes (design §7.6).
//
// ORBIVISOR_DEVSERVER is the binary: `cargo build -p orbivisord --features devserver --bin orbivisor-devserver`.
// Tests that need it call Start, which skips the test when the variable is not set.
package orbtest

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Server is a running devserver.
type Server struct {
	URL           string
	CAPEM         string
	CAFingerprint string
	// AdminToken is an admin API token; Admin uses it.
	AdminToken string
	Admin      *orbclient.Client
	// Node is the id of the devserver's one node.
	Node string

	cmd   *exec.Cmd
	stdin io.WriteCloser
	once  sync.Once
}

// Binary is the devserver path (ORBIVISOR_DEVSERVER), or "" when unset.
func Binary() string { return os.Getenv("ORBIVISOR_DEVSERVER") }

// Start runs a devserver for this test (stopped at cleanup). Extra args go to the devserver
// (`--without-feature disk-attach` makes a cluster in a rolling upgrade). Without
// ORBIVISOR_DEVSERVER the test is skipped.
func Start(t testing.TB, args ...string) *Server {
	t.Helper()
	if Binary() == "" {
		t.Skip("ORBIVISOR_DEVSERVER is not set (cargo build -p orbivisord --features devserver --bin orbivisor-devserver)")
	}
	s, err := Run(args...)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Stop)
	return s
}

// Run runs a devserver (for TestMain); call Stop.
func Run(args ...string) (*Server, error) {
	bin := Binary()
	if bin == "" {
		return nil, fmt.Errorf("set ORBIVISOR_DEVSERVER to the orbivisor-devserver binary")
	}
	cmd := exec.Command(bin, append([]string{"--exit-on-stdin-eof"}, args...)...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if os.Getenv("ORBIVISOR_DEVSERVER_LOG") != "" {
		cmd.Stderr = os.Stderr
	}
	if err := cmd.Start(); err != nil {
		return nil, err
	}
	line := make(chan string, 1)
	go func() {
		r := bufio.NewReader(stdout)
		l, _ := r.ReadString('\n')
		line <- l
		_, _ = io.Copy(io.Discard, r)
	}()
	var info struct {
		URL           string `json:"url"`
		Token         string `json:"token"`
		CAPEM         string `json:"ca_pem"`
		CAFingerprint string `json:"ca_fingerprint"`
		Node          string `json:"node"`
	}
	select {
	case l := <-line:
		if err := json.Unmarshal([]byte(l), &info); err != nil {
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
			return nil, fmt.Errorf("orbivisor-devserver: bad connection line %q: %w", l, err)
		}
	case <-time.After(2 * time.Minute):
		_ = cmd.Process.Kill()
		_ = cmd.Wait()
		return nil, fmt.Errorf("orbivisor-devserver: no connection line after 2 minutes")
	}
	s := &Server{
		URL: info.URL, CAPEM: info.CAPEM, CAFingerprint: info.CAFingerprint, AdminToken: info.Token,
		Node: info.Node, cmd: cmd, stdin: stdin,
	}
	if s.Admin, err = s.Client(info.Token, "test"); err != nil {
		s.Stop()
		return nil, err
	}
	s.Admin.Poll = 50 * time.Millisecond
	return s, nil
}

// Stop ends the devserver (it also ends when this process dies: its standard input closes).
func (s *Server) Stop() {
	s.once.Do(func() {
		_ = s.stdin.Close()
		done := make(chan struct{})
		go func() { _ = s.cmd.Wait(); close(done) }()
		select {
		case <-done:
		case <-time.After(30 * time.Second):
			_ = s.cmd.Process.Kill()
			<-done
		}
	})
}

// Client is a client with this token, pinned by the CA fingerprint like the components.
func (s *Server) Client(token, component string) (*orbclient.Client, error) {
	c, err := orbclient.New(orbclient.Config{
		URL: s.URL, Token: token, CAFingerprint: s.CAFingerprint, Component: component, Version: "test",
	})
	if err != nil {
		return nil, err
	}
	c.Poll = 50 * time.Millisecond
	return c, nil
}

// Credentials are the tokens of one Kubernetes cluster (fence k8s.orbivisor.io/cluster=<Cluster>).
type Credentials struct {
	Cluster string
	// Folder is the id of the VM folder /k8s/<Cluster>.
	Folder string
	CAPI   string
	CSI    string
	CCM    string
}

// roles are the custom roles of `orbivisorctl k8s credentials` (crates/orbivisorctl/src/k8s.rs ROLES).
var roles = map[string][]string{
	"k8s-capi-vms": {"vm.create", "vm.delete", "vm.config", "vm.power", "vm.disk", "system.read"},
	"k8s-csi-vms":  {"vm.disk", "storage.allocate", "system.read"},
	"k8s-allocate": {"storage.allocate", "system.read"},
	"k8s-assign":   {"network.assign", "system.read"},
	"k8s-read":     {"system.read"},
}

type grant struct {
	role   string
	target map[string]any
}

// NewCredentials makes what `orbivisorctl k8s credentials create <cluster> --pool <pools>…` makes —
// VM folder /k8s/<cluster>, the users k8s-<cluster>-{capi,csi,ccm} with grants, and their scoped,
// fenced tokens — through the admin client (networks, templates and load balancer folders are left
// out; the tests that need them add grants).
func (s *Server) NewCredentials(t testing.TB, cluster string, pools ...string) *Credentials {
	t.Helper()
	ctx := context.Background()
	a := s.Admin
	parent := s.folder(t, "k8s", "")
	folder := s.folder(t, cluster, parent)
	roleIDs := map[string]string{}
	var have struct {
		Items []struct{ ID, Name string } `json:"items"`
	}
	must(t, a.Get(ctx, "/access-roles", nil, &have))
	for _, r := range have.Items {
		roleIDs[r.Name] = r.ID
	}
	for name, privs := range roles {
		if roleIDs[name] != "" {
			continue
		}
		var created struct{ ID string }
		must(t, a.Send(ctx, "POST", "/access-roles", map[string]any{"name": name, "privileges": privs}, &created))
		roleIDs[name] = created.ID
	}
	vmFolder := map[string]any{"type": "folder", "id": folder}
	var poolTargets []map[string]any
	for _, p := range pools {
		pool, err := a.Pool(ctx, p)
		must(t, err)
		poolTargets = append(poolTargets, map[string]any{"type": "object", "kind": "storage-pool", "id": pool.ID})
	}
	root := map[string]any{"type": "root"}
	components := map[string][]grant{
		"capi": append([]grant{{"k8s-capi-vms", vmFolder}, {"k8s-read", root}}, poolGrants("k8s-allocate", poolTargets)...),
		"csi":  append([]grant{{"k8s-csi-vms", vmFolder}}, poolGrants("k8s-allocate", poolTargets)...),
		"ccm":  {{"k8s-read", vmFolder}, {"k8s-read", root}},
	}
	c := &Credentials{Cluster: cluster, Folder: folder}
	for _, comp := range []string{"capi", "csi", "ccm"} {
		name := "k8s-" + cluster + "-" + comp
		var user struct{ ID string }
		must(t, a.Send(ctx, "POST", "/users", map[string]any{
			"name": name, "password": strings.Repeat("p", 12) + name, "role": "none",
		}, &user))
		privs := map[string]bool{}
		var targets []map[string]any
		for _, g := range components[comp] {
			must(t, a.Send(ctx, "POST", "/grants", map[string]any{
				"principal": map[string]any{"type": "user", "id": user.ID},
				"role":      map[string]any{"type": "custom", "id": roleIDs[g.role]},
				"target":    g.target,
			}, nil))
			for _, p := range roles[g.role] {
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
				"fence":      naming.ClusterSelector(cluster),
			},
		}, &tok))
		switch comp {
		case "capi":
			c.CAPI = tok.Secret
		case "csi":
			c.CSI = tok.Secret
		case "ccm":
			c.CCM = tok.Secret
		}
	}
	return c
}

func poolGrants(role string, targets []map[string]any) []grant {
	var out []grant
	for _, t := range targets {
		out = append(out, grant{role, t})
	}
	return out
}

// folder returns the id of the VM folder name under parent ("" = top), making it when missing.
func (s *Server) folder(t testing.TB, name, parent string) string {
	t.Helper()
	ctx := context.Background()
	var l struct {
		Items []struct {
			ID   string `json:"id"`
			Spec struct {
				Name   string `json:"name"`
				Kind   string `json:"kind"`
				Parent string `json:"parent"`
			} `json:"spec"`
		} `json:"items"`
	}
	must(t, s.Admin.Get(ctx, "/folders", nil, &l))
	for _, f := range l.Items {
		vmish := f.Spec.Kind == "vm" || f.Spec.Kind == "workspace" // plan 102: kind "vm" makes a workspace
		if f.Spec.Name == name && vmish && f.Spec.Parent == parent {
			return f.ID
		}
	}
	body := map[string]any{"name": name, "kind": "vm"}
	if parent != "" {
		body["parent"] = parent
	}
	var created struct{ ID string }
	must(t, s.Admin.Send(ctx, "POST", "/folders", body, &created))
	return created.ID
}

// NewVM makes a VM (1 vCPU, 256 MiB, virt; a virtio-scsi controller when scsi) in the cluster's folder
// with its cluster label, as CAPI does, and starts it when running. It returns the VM id.
func (s *Server) NewVM(t testing.TB, c *Credentials, name string, running, scsi bool) string {
	t.Helper()
	ctx := context.Background()
	var vm orbclient.VM
	must(t, s.Admin.Send(ctx, "POST", "/vms", map[string]any{
		"name":   name,
		"labels": naming.ClusterSelector(c.Cluster),
		"spec": map[string]any{
			"cpu": map[string]any{"cores": 1}, "memory_mib": 256, "machine": "virt",
			"folder": c.Folder, "scsi_controller": scsi,
		},
	}, &vm))
	if running {
		var task orbclient.Task
		must(t, s.Admin.Send(ctx, "POST", "/vms/"+vm.ID+"/actions/start", nil, &task))
		if task.ID != "" {
			_, err := s.Admin.WaitTask(ctx, task.ID)
			must(t, err)
		}
		deadline := time.Now().Add(30 * time.Second)
		for {
			v, err := s.Admin.VM(ctx, vm.ID)
			must(t, err)
			if v.Status.Phase == "running" {
				break
			}
			if time.Now().After(deadline) {
				t.Fatalf("VM %s did not start: %s", name, v.Status.Phase)
			}
			time.Sleep(50 * time.Millisecond)
		}
	}
	return vm.ID
}

func must(t testing.TB, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}
