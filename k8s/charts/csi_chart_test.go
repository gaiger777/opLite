// Package charts holds the tests of the Helm charts (helm lint, helm template fixtures).
package charts

import (
	"bufio"
	"bytes"
	"errors"
	"flag"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"go.yaml.in/yaml/v3"
)

var update = flag.Bool("update", false, "rewrite the helm template fixtures")

// helm is the helm binary; without one the test is skipped — except in CI, which installs it.
func helm(t *testing.T) string {
	t.Helper()
	p, err := exec.LookPath("helm")
	if err != nil {
		if os.Getenv("CI") != "" {
			t.Fatal("helm is not installed")
		}
		t.Skip("helm is not installed")
	}
	return p
}

func run(t *testing.T, name string, args ...string) (string, error) {
	t.Helper()
	var out, stderr bytes.Buffer
	cmd := exec.Command(name, args...)
	cmd.Stdout, cmd.Stderr = &out, &stderr
	err := cmd.Run()
	if err != nil {
		return out.String() + stderr.String(), err
	}
	return out.String(), nil
}

// versions reads k8s/versions.env.
func versions(t *testing.T) map[string]string {
	t.Helper()
	f, err := os.Open(filepath.Join("..", "versions.env"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	out := map[string]string{}
	s := bufio.NewScanner(f)
	for s.Scan() {
		line := strings.TrimSpace(s.Text())
		if k, v, ok := strings.Cut(line, "="); ok && !strings.HasPrefix(line, "#") {
			out[k] = v
		}
	}
	return out
}

// docs splits a rendered chart into objects.
func docs(t *testing.T, rendered string) []map[string]any {
	t.Helper()
	var out []map[string]any
	dec := yaml.NewDecoder(strings.NewReader(rendered))
	for {
		var d map[string]any
		err := dec.Decode(&d)
		if errors.Is(err, io.EOF) {
			return out
		}
		if err != nil {
			t.Fatal(err)
		}
		if d != nil {
			out = append(out, d)
		}
	}
}

// get walks a decoded object by keys and list indexes.
func get(v any, path ...any) any {
	for _, p := range path {
		switch k := p.(type) {
		case string:
			m, _ := v.(map[string]any)
			v = m[k]
		case int:
			l, _ := v.([]any)
			if k >= len(l) {
				return nil
			}
			v = l[k]
		}
	}
	return v
}

func find(objs []map[string]any, kind, name string) map[string]any {
	for _, o := range objs {
		if o["kind"] == kind && get(o, "metadata", "name") == name {
			return o
		}
	}
	return nil
}

// sidecarVersion maps the sig-storage images to their versions.env keys.
var sidecarVersion = map[string]string{
	"csi-provisioner":           "CSI_PROVISIONER_VERSION",
	"csi-attacher":              "CSI_ATTACHER_VERSION",
	"csi-resizer":               "CSI_RESIZER_VERSION",
	"csi-snapshotter":           "CSI_SNAPSHOTTER_VERSION",
	"snapshot-controller":       "SNAPSHOT_CONTROLLER_VERSION",
	"csi-node-driver-registrar": "CSI_NODE_DRIVER_REGISTRAR_VERSION",
	"livenessprobe":             "LIVENESSPROBE_VERSION",
}

var csiValues = []string{"--set", "region=orb", "--set", "storageClass.pool=shared", "--set", "snapshotController.install=true"}

// The orbivisor-csi chart lints, renders as the fixture, pins every sidecar to versions.env and
// gives the node plugin no credentials.
func TestCSIChart(t *testing.T) {
	h := helm(t)
	if out, err := run(t, h, append([]string{"lint", "--strict", "orbivisor-csi"}, csiValues...)...); err != nil {
		t.Fatalf("helm lint: %v\n%s", err, out)
	}
	tmpl := []string{"template", "orbivisor-csi", "orbivisor-csi", "--namespace", "kube-system", "--kube-version", "1.34.0"}
	if out, err := run(t, h, append(tmpl, "--set", "storageClass.pool=shared")...); err == nil || !strings.Contains(out, "region is required") {
		t.Fatalf("rendered without a region: %v\n%s", err, out)
	}
	rendered, err := run(t, h, append(tmpl, csiValues...)...)
	if err != nil {
		t.Fatalf("helm template: %v\n%s", err, rendered)
	}
	golden := filepath.Join("testdata", "orbivisor-csi.yaml")
	if *update {
		if err := os.WriteFile(golden, []byte(rendered), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	want, err := os.ReadFile(golden)
	if err != nil {
		t.Fatal(err)
	}
	if rendered != string(want) {
		t.Errorf("helm template differs from %s (go test ./charts -update to rewrite it)", golden)
	}

	objs := docs(t, rendered)
	env := versions(t)
	seen := map[string]bool{}
	for _, o := range objs {
		containers, _ := get(o, "spec", "template", "spec", "containers").([]any)
		for _, c := range containers {
			image, _ := get(c, "image").(string)
			name, tag, _ := strings.Cut(strings.TrimPrefix(image, "registry.k8s.io/sig-storage/"), ":")
			if !strings.HasPrefix(image, "registry.k8s.io/") {
				continue
			}
			key, ok := sidecarVersion[name]
			if !ok {
				t.Errorf("%s: no versions.env pin for %s", get(o, "metadata", "name"), image)
				continue
			}
			if tag != env[key] {
				t.Errorf("%s: %s, versions.env %s=%s", get(o, "metadata", "name"), image, key, env[key])
			}
			seen[name] = true
		}
	}
	for name := range sidecarVersion {
		if !seen[name] {
			t.Errorf("%s is not in the chart", name)
		}
	}

	ctrl := find(objs, "Deployment", "orbivisor-csi-controller")
	if ctrl == nil || get(ctrl, "spec", "replicas") != 2 {
		t.Fatalf("controller %v", get(ctrl, "spec", "replicas"))
	}
	if get(ctrl, "spec", "template", "spec", "volumes", 1, "secret", "secretName") != "orbivisor-csi" {
		t.Errorf("controller config %v", get(ctrl, "spec", "template", "spec", "volumes"))
	}
	// The node plugin: no Secret, no environment, no Kubernetes API token.
	node := find(objs, "DaemonSet", "orbivisor-csi-node")
	if node == nil || get(node, "spec", "template", "spec", "automountServiceAccountToken") != false {
		t.Fatalf("node %v", node)
	}
	vols, _ := get(node, "spec", "template", "spec", "volumes").([]any)
	for _, v := range vols {
		if get(v, "hostPath") == nil {
			t.Errorf("node volume %v is not a host path", v)
		}
	}
	containers, _ := get(node, "spec", "template", "spec", "containers").([]any)
	for _, c := range containers {
		if get(c, "env") != nil || get(c, "envFrom") != nil {
			t.Errorf("node container %v has an environment", get(c, "name"))
		}
	}
	for _, kind := range []string{"CSIDriver", "StorageClass", "VolumeSnapshotClass", "DaemonSet"} {
		if !strings.Contains(rendered, "\nkind: "+kind+"\n") {
			t.Errorf("no %s", kind)
		}
	}
}

// The chart's crds/ are external-snapshotter's three snapshot CRDs.
func TestCSIChartSnapshotCRDs(t *testing.T) {
	files, err := filepath.Glob(filepath.Join("orbivisor-csi", "crds", "*.yaml"))
	if err != nil || len(files) != 3 {
		t.Fatalf("%v %v", files, err)
	}
	for _, f := range files {
		raw, err := os.ReadFile(f)
		if err != nil {
			t.Fatal(err)
		}
		d := docs(t, string(raw))
		if len(d) != 1 || d[0]["kind"] != "CustomResourceDefinition" || get(d[0], "spec", "group") != "snapshot.storage.k8s.io" {
			t.Errorf("%s", f)
		}
	}
}
