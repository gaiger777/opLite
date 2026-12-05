//go:build e2e

package e2e

import (
	"context"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"

	"github.com/gaiger777/opLite/k8s/internal/naming"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

const ns = "orbivisor-e2e"

// TestWorkloadCluster is design §15.1 in one run. Each step fails the test and stops the run; the
// cleanup (unless E2E_KEEP=1) deletes the workload cluster, the credentials' users, grants, tokens,
// roles and folder it made, and the kind cluster.
func TestWorkloadCluster(t *testing.T) {
	e := loadEnv(t)
	ctx := context.Background()
	admin, err := orbclient.New(orbclient.Config{URL: e.URL, Token: e.Token, CAFingerprint: e.CAFingerprint, Component: "e2e"})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := admin.RequireFeatures(ctx, "disk-ids", "disk-attach", "volume-snapshots", "k8s-integration"); err != nil {
		t.Fatal(err)
	}
	selector := naming.ClusterSelector(e.Cluster)
	if vms, err := admin.VMs(ctx, selector); err != nil || len(vms) > 0 {
		t.Fatalf("Orbivisor already has VMs of cluster %s (%d, %v) — pick another E2E_CLUSTER", e.Cluster, len(vms), err)
	}

	mgmt := e.managementCluster(t, ctx)
	creds := e.credentials(t, ctx, admin, e.Cluster)
	mgmt.apply(ctx, secretNamed(t, creds, "orbivisor-capi-credentials"))
	e.clusterctlInit(t, ctx, mgmt)

	wl := e.createCluster(t, ctx, mgmt)
	e.installAddons(t, ctx, wl, creds)
	e.waitNodes(t, ctx, wl, 2)
	t.Log("cluster up: control plane 1 + worker 1, CSI and CCM installed")

	firstNode := e.storage(t, ctx, wl, admin)
	e.scaleWorkers(t, ctx, mgmt, wl, 2)
	e.reattach(t, ctx, wl, admin, firstNode)
	vip := e.loadBalancer(t, ctx, wl, admin)
	e.scaleWorkers(t, ctx, mgmt, wl, 1)
	e.curl(t, ctx, vip)
	e.fence(t, ctx, admin, creds)

	e.deleteWorkloads(t, ctx, wl, admin)
	e.deleteCluster(t, ctx, mgmt, admin)
}

// managementCluster is E2E_MGMT_KUBECONFIG or a new kind cluster with the provider image loaded.
func (e *env) managementCluster(t *testing.T, ctx context.Context) kube {
	if e.MgmtKubeconfig != "" {
		return kube{t, e.MgmtKubeconfig}
	}
	name := "orbivisor-e2e"
	kc := filepath.Join(e.dir, "mgmt.kubeconfig")
	start := time.Now()
	run(t, ctx, nil, nil, "kind", "create", "cluster", "--name", name, "--image", e.versions["KIND_NODE_IMAGE"],
		"--kubeconfig", kc, "--wait", "5m")
	t.Logf("kind management cluster: %s", time.Since(start).Round(time.Second))
	if !e.Keep {
		t.Cleanup(func() {
			if _, err := tryRun(context.Background(), nil, nil, "kind", "delete", "cluster", "--name", name); err != nil {
				t.Logf("cleanup: kind delete cluster: %v", err)
			}
		})
	}
	if e.CAPIImageArchive != "" {
		run(t, ctx, nil, nil, "kind", "load", "image-archive", e.CAPIImageArchive, "--name", name)
	}
	return kube{t, kc}
}

// credentials runs `orbivisorctl k8s credentials create` and registers the cleanup of what it made.
func (e *env) credentials(t *testing.T, ctx context.Context, admin *orbclient.Client, cluster string) []string {
	var roles struct {
		Items []struct{ ID, Name string } `json:"items"`
	}
	if err := admin.Get(ctx, "/access-roles", nil, &roles); err != nil {
		t.Fatal(err)
	}
	before := map[string]bool{}
	for _, r := range roles.Items {
		before[r.Name] = true
	}
	folder := "/k8s/" + cluster
	_, folderErr := admin.FolderByPath(ctx, "vm:"+folder)
	args := []string{"k8s", "credentials", "create", cluster, "--pool", e.Pool, "--network", e.Network,
		"--lb-network", e.LBFolder, "--template", e.Template, "--expires", "2d"}
	if e.LBNetwork != e.Network {
		args = append(args, "--network", e.LBNetwork)
	}
	if e.ExternalNetwork != "" {
		args = append(args, "--external-network", e.ExternalNetwork)
	}
	if !e.Keep {
		t.Cleanup(func() { e.deleteCredentials(t, admin, cluster, before, folderErr != nil) })
	}
	return splitYAML(run(t, ctx, nil, nil, "orbivisorctl", args...))
}

// deleteCredentials removes the tokens, grants and users `k8s credentials` made for the cluster, the
// roles it made (not there before the test) when no grant uses them, and the VM folder when it made it.
func (e *env) deleteCredentials(t *testing.T, admin *orbclient.Client, cluster string, rolesBefore map[string]bool, folderMade bool) {
	ctx := context.Background()
	prefix := "k8s-" + cluster + "-"
	type item struct {
		ID   string `json:"id"`
		Name string `json:"name"`
		// User is a token's
		User string `json:"user"`
		Spec struct {
			Principal struct{ ID string } `json:"principal"`
			Role      struct{ ID string } `json:"role"`
		} `json:"spec"`
	}
	var users, tokens, grants, roles struct{ Items []item }
	for path, out := range map[string]any{"/users": &users, "/tokens": &tokens, "/grants": &grants, "/access-roles": &roles} {
		if err := admin.Get(ctx, path, nil, out); err != nil {
			t.Logf("cleanup: %s: %v", path, err)
			return
		}
	}
	ours := map[string]bool{}
	for _, u := range users.Items {
		if strings.HasPrefix(u.Name, prefix) {
			ours[u.ID] = true
		}
	}
	for _, tk := range tokens.Items {
		if strings.HasPrefix(tk.Name, prefix) || ours[tk.User] {
			logErr(t, "token "+tk.Name, admin.Send(ctx, http.MethodDelete, "/tokens/"+tk.ID, nil, nil))
		}
	}
	used := map[string]bool{}
	for _, g := range grants.Items {
		if ours[g.Spec.Principal.ID] {
			logErr(t, "grant "+g.ID, admin.Send(ctx, http.MethodDelete, "/grants/"+g.ID, nil, nil))
		} else {
			used[g.Spec.Role.ID] = true
		}
	}
	for id := range ours {
		logErr(t, "user "+id, admin.Send(ctx, http.MethodDelete, "/users/"+id, nil, nil))
	}
	for _, r := range roles.Items {
		if strings.HasPrefix(r.Name, "k8s-") && !rolesBefore[r.Name] && !used[r.ID] {
			logErr(t, "role "+r.Name, admin.Send(ctx, http.MethodDelete, "/access-roles/"+r.ID, nil, nil))
		}
	}
	if folderMade {
		if id, err := admin.FolderByPath(ctx, "vm:/k8s/"+cluster); err == nil {
			logErr(t, "folder /k8s/"+cluster, admin.Send(ctx, http.MethodDelete, "/folders/"+id, nil, nil))
		}
		// /k8s too when nothing else is in it (a 409 leaves it)
		if id, err := admin.FolderByPath(ctx, "vm:/k8s"); err == nil {
			_ = admin.Send(ctx, http.MethodDelete, "/folders/"+id, nil, nil)
		}
	}
}

func logErr(t *testing.T, what string, err error) {
	if err != nil && !orbclient.IsNotFound(err) {
		t.Logf("cleanup: %s: %v", what, err)
	}
}

// clusterctlInit installs Cluster API and infrastructure-orbivisor from k8s/templates (a local
// clusterctl repository).
func (e *env) clusterctlInit(t *testing.T, ctx context.Context, mgmt kube) {
	repo := filepath.Join(e.dir, "repo", "infrastructure-orbivisor", "v0.1.0")
	if err := os.MkdirAll(repo, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, f := range []string{"infrastructure-components.yaml", "metadata.yaml", "cluster-template-lab.yaml"} {
		b, err := os.ReadFile(filepath.Join("..", "..", "templates", f))
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(repo, f), b, 0o644); err != nil {
			t.Fatal(err)
		}
	}
	cfg := filepath.Join(e.dir, "clusterctl.yaml")
	if err := os.WriteFile(cfg, []byte(fmt.Sprintf(`providers:
  - name: orbivisor
    type: InfrastructureProvider
    url: file://%s/infrastructure-components.yaml
`, repo)), 0o644); err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	env := []string{"ORBIVISOR_CAPI_IMAGE=docker.io/library/orbivisor-capi:" + e.ImageTag, "CLUSTER_TOPOLOGY=false"}
	run(t, ctx, env, nil, "clusterctl", "init", "--kubeconfig", mgmt.kubeconfig, "--config", cfg,
		"--core", "cluster-api:"+e.versions["CLUSTER_API_VERSION"],
		"--bootstrap", "kubeadm:"+e.versions["CLUSTER_API_VERSION"],
		"--control-plane", "kubeadm:"+e.versions["CLUSTER_API_VERSION"],
		"--infrastructure", "orbivisor:v0.1.0", "--wait-providers")
	t.Logf("clusterctl init: %s", time.Since(start).Round(time.Second))
}

// createCluster generates the lab flavor (control plane 1, worker 1), applies it and waits (up to
// E2E_CLUSTER_TIMEOUT) for the control plane; it returns kubectl for the workload cluster.
func (e *env) createCluster(t *testing.T, ctx context.Context, mgmt kube) kube {
	env := []string{
		"ORBIVISOR_TEMPLATE=" + e.Template, "ORBIVISOR_POOL=" + e.Pool, "ORBIVISOR_NETWORK=" + e.Network,
		"ORBIVISOR_LB_NETWORK=" + e.LBNetwork, "ORBIVISOR_LB_FOLDER=" + e.LBFolder, "POD_CIDR=" + e.PodCIDR,
	}
	for k, v := range e.Sizes {
		env = append(env, k+"="+v)
	}
	yaml := run(t, ctx, env, nil, "clusterctl", "generate", "cluster", e.Cluster, "--kubeconfig", mgmt.kubeconfig,
		"--config", filepath.Join(e.dir, "clusterctl.yaml"), "--infrastructure", "orbivisor:v0.1.0", "--flavor", "lab",
		"--target-namespace", "default", "--kubernetes-version", e.KubernetesVersion,
		"--control-plane-machine-count", "1", "--worker-machine-count", "1")
	yaml = e.patchClusterYAML(t, yaml)
	if err := os.WriteFile(filepath.Join(e.dir, "cluster.yaml"), []byte(yaml), 0o644); err != nil {
		t.Fatal(err)
	}
	start := time.Now()
	mgmt.apply(ctx, yaml)
	if !e.Keep {
		t.Cleanup(func() {
			// what deleteCluster did not get to (a failed step)
			if _, err := tryRun(context.Background(), nil, nil, "kubectl", "--kubeconfig", mgmt.kubeconfig, "delete",
				"cluster", e.Cluster, "--ignore-not-found", "--timeout", "30m"); err != nil {
				t.Logf("cleanup: delete cluster: %v", err)
			}
		})
	}
	eventually(t, ctx, e.ClusterTimeout, 20*time.Second, "control plane initialized", func() (bool, string) {
		out, _ := mgmt.try(ctx, "get", "cluster", e.Cluster, "-o",
			"jsonpath={.status.initialization.controlPlaneInitialized} {.status.phase}")
		machines, _ := mgmt.try(ctx, "get", "machines", "-l", "cluster.x-k8s.io/cluster-name="+e.Cluster, "-o",
			"jsonpath={range .items[*]}{.metadata.name}={.status.phase} {end}")
		return strings.HasPrefix(out, "true"), "cluster " + out + "; machines " + machines
	})
	t.Logf("control plane up after %s", time.Since(start).Round(time.Second))
	kc := filepath.Join(e.dir, "workload.kubeconfig")
	b := run(t, ctx, nil, nil, "clusterctl", "get", "kubeconfig", e.Cluster, "--kubeconfig", mgmt.kubeconfig, "-n", "default")
	if err := os.WriteFile(kc, []byte(b), 0o600); err != nil {
		t.Fatal(err)
	}
	if !e.Keep {
		// runs before the cluster's deletion (cleanups are last in, first out): after a failed step the
		// CSI driver and the CCM must still be there to delete the PVs, the snapshot and the Service LB
		t.Cleanup(func() {
			if e.workloadsDeleted {
				return
			}
			if _, err := tryRun(context.Background(), nil, nil, "kubectl", "--kubeconfig", kc, "delete", "namespace", ns,
				"--ignore-not-found", "--timeout", "10m"); err != nil {
				t.Logf("cleanup: delete namespace %s: %v", ns, err)
			}
		})
	}
	return kube{t, kc}
}

// patchClusterYAML gives the API server's load balancer an external VIP on E2E_EXTERNAL_NETWORK (the
// management cluster reaches the endpoint there) and makes every node import the component images
// (E2E_NODE_IMAGES_URL) after the lab install script — they are not published.
func (e *env) patchClusterYAML(t *testing.T, yaml string) string {
	install := "- /usr/local/sbin/orbivisor-lab-install.sh " + e.KubernetesVersion
	// clusterctl re-serializes the template (no comments, keys sorted): the OrbivisorCluster's endpoint is
	// the one "    loadBalancer:" line
	if strings.Count(yaml, install) != 2 || strings.Count(yaml, "\n    loadBalancer:\n") != 1 {
		t.Fatalf("the lab flavor changed: %q twice and one endpoint load balancer expected", install)
	}
	var out []string
	for _, l := range strings.Split(yaml, "\n") {
		out = append(out, l)
		indent := l[:len(l)-len(strings.TrimLeft(l, " "))]
		switch {
		case strings.TrimSpace(l) == install && e.NodeImagesURL != "":
			out = append(out, indent+"- curl -fsSL "+e.NodeImagesURL+" | ctr -n k8s.io images import -")
		case l == "    loadBalancer:" && e.ExternalNetwork != "":
			out = append(out, "      externalNetwork: "+e.ExternalNetwork)
		}
	}
	return strings.Join(out, "\n")
}

// installAddons: the CNI, the CSI and CCM Secrets, the CCM and the CSI driver (with the snapshot
// controller — kubeadm clusters have none).
func (e *env) installAddons(t *testing.T, ctx context.Context, wl kube, creds []string) {
	start := time.Now()
	wl.run(ctx, "apply", "-f", e.CNIManifest)
	wl.apply(ctx, secretNamed(t, creds, "orbivisor-csi"))
	wl.apply(ctx, secretNamed(t, creds, "orbivisor-ccm"))
	ccm := []string{"upgrade", "--install", "orbivisor-ccm", filepath.Join("..", "..", "charts", "orbivisor-ccm"),
		"--kubeconfig", wl.kubeconfig, "-n", "kube-system", "--set", "image.tag=" + e.ImageTag,
		"--set", "loadBalancer.lbNetwork=" + e.LBNetwork, "--set", "loadBalancer.lbFolder=" + e.LBFolder,
		"--set", "replicas=1"}
	if e.ExternalNetwork != "" {
		ccm = append(ccm, "--set", "loadBalancer.externalNetwork="+e.ExternalNetwork)
	}
	run(t, ctx, nil, nil, "helm", ccm...)
	features, err := e.adminClient(t).Features(ctx)
	if err != nil {
		t.Fatal(err)
	}
	run(t, ctx, nil, nil, "helm", "upgrade", "--install", "orbivisor-csi", filepath.Join("..", "..", "charts", "orbivisor-csi"),
		"--kubeconfig", wl.kubeconfig, "-n", "kube-system", "--set", "image.tag="+e.ImageTag,
		"--set", "region="+features.Name, "--set", "storageClass.pool="+e.Pool,
		"--set", "controller.replicas=1", "--set", "snapshotController.install=true", "--set", "snapshotController.replicas=1")
	t.Logf("addons applied: %s", time.Since(start).Round(time.Second))
}

func (e *env) adminClient(t *testing.T) *orbclient.Client {
	c, err := orbclient.New(orbclient.Config{URL: e.URL, Token: e.Token, CAFingerprint: e.CAFingerprint, Component: "e2e"})
	if err != nil {
		t.Fatal(err)
	}
	return c
}

// waitNodes waits for n Ready nodes, each initialized by the CCM (providerID orbivisor://, no
// uninitialized taint).
func (e *env) waitNodes(t *testing.T, ctx context.Context, wl kube, n int) {
	eventually(t, ctx, e.ClusterTimeout, 15*time.Second, fmt.Sprintf("%d nodes Ready and initialized", n), func() (bool, string) {
		out, err := wl.try(ctx, "get", "nodes", "-o",
			`jsonpath={range .items[*]}{.metadata.name}|{.spec.providerID}|{.status.conditions[?(@.type=="Ready")].status}|{.spec.taints[*].key}{"\n"}{end}`)
		if err != nil {
			return false, err.Error()
		}
		ready := 0
		for _, l := range strings.Split(strings.TrimSpace(out), "\n") {
			f := strings.Split(l, "|")
			if len(f) == 4 && strings.HasPrefix(f[1], "orbivisor://") && f[2] == "True" &&
				!strings.Contains(f[3], "node.cloudprovider.kubernetes.io/uninitialized") {
				ready++
			}
		}
		return ready == n, strings.ReplaceAll(strings.TrimSpace(out), "\n", "; ")
	})
}

// storage: a PVC written and read, expanded online, snapshotted, restored into a new PVC, and a block
// PVC. It returns the node of the first pod.
func (e *env) storage(t *testing.T, ctx context.Context, wl kube, admin *orbclient.Client) string {
	wl.apply(ctx, namespaceYAML+pvcYAML("data", "1Gi", "Filesystem", "")+podYAML("writer", "data", "", "echo hello-orbivisor > /data/f && sync"))
	e.waitPod(t, ctx, wl, "writer")
	if got := strings.TrimSpace(wl.run(ctx, "-n", ns, "exec", "writer", "--", "cat", "/data/f")); got != "hello-orbivisor" {
		t.Fatalf("read back %q", got)
	}
	node := strings.TrimSpace(wl.run(ctx, "-n", ns, "get", "pod", "writer", "-o", "jsonpath={.spec.nodeName}"))
	pv := strings.TrimSpace(wl.run(ctx, "-n", ns, "get", "pvc", "data", "-o", "jsonpath={.spec.volumeName}"))
	vols, err := admin.Volumes(ctx, map[string]string{naming.PVLabel: pv})
	if err != nil || len(vols) != 1 || vols[0].Labels[naming.ClusterLabel] != e.Cluster {
		t.Fatalf("the PV's Orbivisor volume (label %s=%s): %v %v", naming.PVLabel, pv, vols, err)
	}
	t.Logf("PVC data → volume %s on node %s", vols[0].Name, node)

	// online expansion
	wl.run(ctx, "-n", ns, "patch", "pvc", "data", "--type", "merge", "-p", `{"spec":{"resources":{"requests":{"storage":"2Gi"}}}}`)
	eventually(t, ctx, e.Step, 10*time.Second, "online expansion to 2Gi", func() (bool, string) {
		out, err := wl.try(ctx, "-n", ns, "exec", "writer", "--", "df", "-k", "/data")
		if err != nil {
			return false, err.Error()
		}
		f := strings.Fields(lastLine(out))
		if len(f) < 2 {
			return false, out
		}
		kb, _ := strconv.Atoi(f[1])
		return kb > 1536*1024, "df " + f[1] + " KiB"
	})

	// snapshot → restore
	wl.apply(ctx, snapshotYAML("snap", "data"))
	eventually(t, ctx, e.Step, 10*time.Second, "VolumeSnapshot ready", func() (bool, string) {
		out, _ := wl.try(ctx, "-n", ns, "get", "volumesnapshot", "snap", "-o", "jsonpath={.status.readyToUse} {.status.error.message}")
		return strings.HasPrefix(out, "true"), out
	})
	wl.apply(ctx, pvcYAML("restored", "2Gi", "Filesystem", "snap")+podYAML("reader", "restored", "", "true"))
	e.waitPod(t, ctx, wl, "reader")
	if got := strings.TrimSpace(wl.run(ctx, "-n", ns, "exec", "reader", "--", "cat", "/data/f")); got != "hello-orbivisor" {
		t.Fatalf("the restored PVC holds %q", got)
	}

	// block volume
	wl.apply(ctx, pvcYAML("raw", "1Gi", "Block", "")+blockPodYAML("block", "raw"))
	e.waitPod(t, ctx, wl, "block")
	got := wl.run(ctx, "-n", ns, "exec", "block", "--", "sh", "-c",
		"echo block-ok | dd of=/dev/xvda bs=512 count=1 conv=sync 2>/dev/null && dd if=/dev/xvda bs=512 count=1 2>/dev/null | head -c 8")
	if got != "block-ok" {
		t.Fatalf("the block volume read %q", got)
	}
	// the restored and block pods are done; free the worker's memory
	wl.run(ctx, "-n", ns, "delete", "pod", "reader", "block", "--wait")
	return node
}

func lastLine(s string) string {
	lines := strings.Split(strings.TrimSpace(s), "\n")
	return lines[len(lines)-1]
}

func (e *env) waitPod(t *testing.T, ctx context.Context, wl kube, pod string) {
	eventually(t, ctx, e.Step, 10*time.Second, "pod "+pod+" running", func() (bool, string) {
		out, _ := wl.try(ctx, "-n", ns, "get", "pod", pod, "-o",
			`jsonpath={.status.phase} {.status.containerStatuses[0].state.waiting.reason}`)
		if !strings.HasPrefix(out, "Running") {
			ev, _ := wl.try(ctx, "-n", ns, "get", "events", "--field-selector", "involvedObject.name="+pod,
				"--sort-by", ".lastTimestamp", "-o", "jsonpath={range .items[-1:]}{.reason}: {.message}{end}")
			out += " / " + ev
		}
		return strings.HasPrefix(out, "Running"), out
	})
}

// scaleWorkers sets the MachineDeployment's replicas and waits for that many Running worker machines and
// Ready nodes (control plane + n).
func (e *env) scaleWorkers(t *testing.T, ctx context.Context, mgmt, wl kube, n int) {
	start := time.Now()
	md := e.Cluster + "-md-0"
	mgmt.run(ctx, "patch", "machinedeployment", md, "--type", "merge", "-p", fmt.Sprintf(`{"spec":{"replicas":%d}}`, n))
	eventually(t, ctx, e.ClusterTimeout, 20*time.Second, fmt.Sprintf("MachineDeployment → %d", n), func() (bool, string) {
		out, _ := mgmt.try(ctx, "get", "machines", "-l", "cluster.x-k8s.io/deployment-name="+md, "-o",
			"jsonpath={range .items[*]}{.status.phase} {end}")
		phases := strings.Fields(out)
		running := 0
		for _, p := range phases {
			if p == "Running" {
				running++
			}
		}
		return running == n && len(phases) == n, out
	})
	e.waitNodes(t, ctx, wl, n+1)
	t.Logf("scaled to %d workers in %s", n, time.Since(start).Round(time.Second))
}

// reattach moves the PVC's pod to another node: the volume is detached from the first node VM and
// attached to the other.
func (e *env) reattach(t *testing.T, ctx context.Context, wl kube, admin *orbclient.Client, first string) {
	wl.run(ctx, "-n", ns, "delete", "pod", "writer", "--wait")
	wl.apply(ctx, podYAML("writer2", "data", first, "true"))
	e.waitPod(t, ctx, wl, "writer2")
	node := strings.TrimSpace(wl.run(ctx, "-n", ns, "get", "pod", "writer2", "-o", "jsonpath={.spec.nodeName}"))
	if node == first {
		t.Fatalf("writer2 ran on %s again", node)
	}
	if got := strings.TrimSpace(wl.run(ctx, "-n", ns, "exec", "writer2", "--", "cat", "/data/f")); got != "hello-orbivisor" {
		t.Fatalf("after the re-attach the PVC holds %q", got)
	}
	vms, err := admin.VMs(ctx, naming.ClusterSelector(e.Cluster))
	if err != nil {
		t.Fatal(err)
	}
	pv := strings.TrimSpace(wl.run(ctx, "-n", ns, "get", "pvc", "data", "-o", "jsonpath={.spec.volumeName}"))
	vols, err := admin.Volumes(ctx, map[string]string{naming.PVLabel: pv})
	if err != nil || len(vols) != 1 {
		t.Fatalf("volume of %s: %v %v", pv, vols, err)
	}
	users := orbclient.DiskUsers(vms)[vols[0].Name]
	if len(users) != 1 {
		t.Fatalf("volume %s is attached to %v", vols[0].Name, users)
	}
	for _, vm := range vms {
		if vm.ID == users[0] && vm.Name != node {
			t.Fatalf("volume %s is on VM %s, the pod on node %s", vols[0].Name, vm.Name, node)
		}
	}
	t.Logf("PVC data re-attached: %s → %s", first, node)
}

// loadBalancer exposes nginx as a type LoadBalancer Service and fetches it through the VIP.
func (e *env) loadBalancer(t *testing.T, ctx context.Context, wl kube, admin *orbclient.Client) string {
	wl.apply(ctx, nginxYAML)
	var vip string
	eventually(t, ctx, e.Step, 10*time.Second, "LoadBalancer ingress", func() (bool, string) {
		out, _ := wl.try(ctx, "-n", ns, "get", "svc", "web", "-o", "jsonpath={.status.loadBalancer.ingress[0].ip}")
		vip = strings.TrimSpace(out)
		return vip != "", "no ingress yet"
	})
	var lbs struct{ Items []orbclient.LoadBalancer }
	if err := admin.Get(ctx, "/load-balancers", orbclient.LabelQuery(map[string]string{naming.ServiceLabel: ns + "/web"}), &lbs); err != nil || len(lbs.Items) != 1 {
		t.Fatalf("the Service's Orbivisor load balancer: %v %v", lbs.Items, err)
	}
	t.Logf("Service web → load balancer %s, VIP %s", lbs.Items[0].Name, vip)
	e.curl(t, ctx, vip)
	return vip
}

func (e *env) curl(t *testing.T, ctx context.Context, vip string) {
	client := &http.Client{Timeout: 10 * time.Second}
	eventually(t, ctx, e.Step, 10*time.Second, "GET http://"+vip, func() (bool, string) {
		resp, err := client.Get("http://" + vip + "/")
		if err != nil {
			return false, err.Error()
		}
		defer resp.Body.Close()
		b, _ := io.ReadAll(resp.Body)
		return resp.StatusCode == 200 && strings.Contains(string(b), "nginx"), resp.Status
	})
}

// fence: cluster B's CSI token makes a volume; cluster A's CSI token can neither delete it nor attach it
// to an A node VM (403 fence_violation, design §13).
func (e *env) fence(t *testing.T, ctx context.Context, admin *orbclient.Client, credsA []string) {
	b := e.Cluster + "-b"
	credsB := e.credentials(t, ctx, admin, b)
	client := func(doc string) *orbclient.Client {
		c, err := orbclient.New(orbclient.Config{URL: e.URL, Token: tokenOf(t, doc), CAFingerprint: e.CAFingerprint, Component: "e2e"})
		if err != nil {
			t.Fatal(err)
		}
		return c
	}
	csiA, csiB := client(secretNamed(t, credsA, "orbivisor-csi")), client(secretNamed(t, credsB, "orbivisor-csi"))
	vol, err := csiB.CreateVolume(ctx, orbclient.CreateVolumeRequest{
		Name: "e2e-fence-" + b, Labels: naming.ClusterSelector(b),
		Spec: orbclient.VolumeSpec{Pool: e.Pool, SizeBytes: 64 << 20, Format: "raw"}, // raw: every pool kind
	}, func(*orbclient.Volume) string { return "" })
	if err != nil {
		t.Fatal(err)
	}
	defer func() { logErr(t, "fence volume", csiB.DeleteVolume(context.Background(), vol.ID)) }()
	if err := csiA.DeleteVolume(ctx, vol.ID); !orbclient.IsForbidden(err) {
		t.Fatalf("A's token deleting B's volume: %v, want 403", err)
	}
	vms, err := admin.VMs(ctx, naming.ClusterSelector(e.Cluster))
	if err != nil || len(vms) == 0 {
		t.Fatalf("A's VMs: %v", err)
	}
	if _, err := csiA.AttachDisk(ctx, vms[0].ID, orbclient.AttachRequest{Volume: vol.ID}); !orbclient.IsForbidden(err) {
		t.Fatalf("A's token attaching B's volume to %s: %v, want 403", vms[0].Name, err)
	}
	t.Log("fence: A's CSI token cannot delete or attach B's volume (403)")
}

// deleteWorkloads deletes the namespace (PVCs with reclaim Delete, the snapshot, the Service) and waits
// until Orbivisor has no PV volume, volume snapshot or Service load balancer of the cluster.
func (e *env) deleteWorkloads(t *testing.T, ctx context.Context, wl kube, admin *orbclient.Client) {
	wl.run(ctx, "delete", "namespace", ns, "--wait", "--timeout", e.Step.String())
	eventually(t, ctx, e.Step, 10*time.Second, "PV volumes, snapshots and Service LBs gone", func() (bool, string) {
		vols, err1 := admin.Volumes(ctx, naming.ClusterSelector(e.Cluster))
		snaps, err2 := admin.Snapshots(ctx, naming.ClusterSelector(e.Cluster))
		var lbs struct{ Items []orbclient.LoadBalancer }
		err3 := admin.Get(ctx, "/load-balancers", orbclient.LabelQuery(map[string]string{naming.ServiceLabel: ns + "/web"}), &lbs)
		pvs := 0
		for _, v := range vols {
			if v.Labels[naming.PVLabel] != "" {
				pvs++
			}
		}
		return err1 == nil && err2 == nil && err3 == nil && pvs == 0 && len(snaps) == 0 && len(lbs.Items) == 0,
			fmt.Sprintf("PV volumes %d, snapshots %d, Service LBs %d (%v %v %v)", pvs, len(snaps), len(lbs.Items), err1, err2, err3)
	})
	e.workloadsDeleted = true
}

// deleteCluster deletes the Cluster and checks Orbivisor has nothing with its label: no VM, no load
// balancer (the API server's), no volume (the machines' disks).
func (e *env) deleteCluster(t *testing.T, ctx context.Context, mgmt kube, admin *orbclient.Client) {
	start := time.Now()
	mgmt.run(ctx, "delete", "cluster", e.Cluster, "--wait", "--timeout", e.ClusterTimeout.String())
	t.Logf("cluster deleted in %s", time.Since(start).Round(time.Second))
	sel := naming.ClusterSelector(e.Cluster)
	vms, err1 := admin.VMs(ctx, sel)
	vols, err2 := admin.Volumes(ctx, sel)
	var lbs struct{ Items []orbclient.LoadBalancer }
	err3 := admin.Get(ctx, "/load-balancers", orbclient.LabelQuery(sel), &lbs)
	if err1 != nil || err2 != nil || err3 != nil || len(vms)+len(vols)+len(lbs.Items) > 0 {
		t.Fatalf("left after the cluster's deletion: VMs %d, volumes %d, LBs %d (%v %v %v)", len(vms), len(vols), len(lbs.Items), err1, err2, err3)
	}
}
