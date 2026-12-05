// Package templates holds the clusterctl files of infrastructure-orbivisor (design §10.6). Its tests
// render every cluster template with clusterctl against golden files, validate the Orbivisor objects in
// them and check infrastructure-components.yaml against `kustomize build ../config/default`.
package templates

import (
	"bufio"
	"bytes"
	"flag"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"

	"k8s.io/apimachinery/pkg/util/validation/field"
	"sigs.k8s.io/yaml"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
)

var update = flag.Bool("update", false, "rewrite the golden files")

// versions reads ../versions.env.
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

func golden(t *testing.T, name string, got []byte) {
	t.Helper()
	path := filepath.Join("testdata", name)
	if *update {
		if err := os.WriteFile(path, got, 0o644); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("%v (go test -run %s -update)", err, t.Name())
	}
	if !bytes.Equal(got, want) {
		t.Errorf("%s differs from the golden file %s (go test -update after checking the change)", name, path)
	}
}

func docs(b []byte) [][]byte {
	var out [][]byte
	for _, d := range bytes.Split(b, []byte("\n---\n")) {
		if len(bytes.TrimSpace(d)) > 0 {
			out = append(out, d)
		}
	}
	return out
}

type head struct {
	Kind     string `json:"kind"`
	Metadata struct {
		Name   string            `json:"name"`
		Labels map[string]string `json:"labels"`
	} `json:"metadata"`
}

// Each cluster template renders with clusterctl (CLUSTERCTL, else clusterctl on PATH) to its golden file,
// and its OrbivisorCluster and OrbivisorMachineTemplates pass the webhooks' validation.
func TestClusterTemplates(t *testing.T) {
	clusterctl := os.Getenv("CLUSTERCTL")
	if clusterctl == "" {
		var err error
		if clusterctl, err = exec.LookPath("clusterctl"); err != nil {
			t.Skip("clusterctl is not on PATH (CLUSTERCTL)")
		}
	}
	files, err := filepath.Glob("cluster-template*.yaml")
	if err != nil || len(files) != 4 {
		t.Fatalf("templates %v %v", files, err)
	}
	home := t.TempDir()
	config := filepath.Join(home, "clusterctl.yaml")
	if err := os.WriteFile(config, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	for _, f := range files {
		cmd := exec.Command(clusterctl, "generate", "cluster", "c1", "--from", f, "--config", config,
			"--kubernetes-version", "v1.36.4", "--control-plane-machine-count", "3", "--worker-machine-count", "2",
			"--target-namespace", "default")
		cmd.Env = []string{
			"HOME=" + home, "PATH=" + os.Getenv("PATH"), "CLUSTERCTL_DISABLE_VERSIONCHECK=true",
			"ORBIVISOR_TEMPLATE=ubuntu-k8s", "ORBIVISOR_POOL=ceph", "ORBIVISOR_NETWORK=k8s-net",
			"ORBIVISOR_LB_NETWORK=k8s-vip", "ORBIVISOR_LB_FOLDER=network:/k8s", "CONTROL_PLANE_ENDPOINT_IP=192.0.2.10",
		}
		var stderr bytes.Buffer
		cmd.Stderr = &stderr
		out, err := cmd.Output()
		if err != nil {
			t.Errorf("%s: %v: %s", f, err, stderr.String())
			continue
		}
		golden(t, strings.TrimSuffix(f, ".yaml")+".golden", out)
		kinds := map[string]int{}
		for _, d := range docs(out) {
			var h head
			if err := yaml.Unmarshal(d, &h); err != nil {
				t.Fatalf("%s: %v", f, err)
			}
			kinds[h.Kind]++
			var errs field.ErrorList
			switch h.Kind {
			case "OrbivisorCluster":
				var c infrav1.OrbivisorCluster
				if err := yaml.UnmarshalStrict(d, &c); err != nil {
					t.Fatalf("%s: %v", f, err)
				}
				c.Spec.Default()
				errs = c.Spec.Validate(field.NewPath("spec"))
			case "OrbivisorMachineTemplate":
				var m infrav1.OrbivisorMachineTemplate
				if err := yaml.UnmarshalStrict(d, &m); err != nil {
					t.Fatalf("%s: %v", f, err)
				}
				errs = m.Spec.Template.Spec.Validate(field.NewPath("spec", "template", "spec"))
			}
			if len(errs) > 0 {
				t.Errorf("%s: %s %s: %v", f, h.Kind, h.Metadata.Name, errs)
			}
		}
		if kinds["Cluster"] != 1 || kinds["OrbivisorCluster"] != 1 || kinds["OrbivisorMachineTemplate"] != 2 ||
			kinds["KubeadmControlPlane"] != 1 || kinds["MachineDeployment"] != 1 || kinds["KubeadmConfigTemplate"] != 1 {
			t.Errorf("%s: kinds %v", f, kinds)
		}
	}
}

// infrastructure-components.yaml is `kustomize build ../config/default` (KUSTOMIZE_VERSION of
// versions.env; `make release-manifests` writes it), with what clusterctl needs: the provider label on
// everything, the contract label on the CRDs, the container `manager`.
func TestInfrastructureComponents(t *testing.T) {
	if testing.Short() {
		t.Skip("go run kustomize")
	}
	v := versions(t)["KUSTOMIZE_VERSION"]
	cmd := exec.Command("go", "run", "sigs.k8s.io/kustomize/kustomize/v5@"+v, "build", filepath.Join("..", "config", "default"))
	var stderr bytes.Buffer
	cmd.Stderr = &stderr
	built, err := cmd.Output()
	if err != nil {
		t.Fatalf("kustomize: %v: %s", err, stderr.String())
	}
	have, err := os.ReadFile("infrastructure-components.yaml")
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(built, have) {
		t.Fatal("infrastructure-components.yaml is not the kustomize build of config/default (make release-manifests)")
	}
	crds := 0
	for _, d := range docs(have) {
		var h head
		if err := yaml.Unmarshal(d, &h); err != nil {
			t.Fatal(err)
		}
		if h.Metadata.Labels["cluster.x-k8s.io/provider"] != "infrastructure-orbivisor" {
			t.Errorf("%s %s has no provider label", h.Kind, h.Metadata.Name)
		}
		switch h.Kind {
		case "CustomResourceDefinition":
			crds++
			if h.Metadata.Labels["cluster.x-k8s.io/v1beta2"] != "v1alpha1" {
				t.Errorf("CRD %s has no contract label", h.Metadata.Name)
			}
		case "Deployment":
			if !bytes.Contains(d, []byte("name: manager\n")) {
				t.Error("the Deployment has no container manager")
			}
		}
	}
	if crds != 4 {
		t.Errorf("%d CRDs", crds)
	}
}

func TestMetadata(t *testing.T) {
	raw, err := os.ReadFile("metadata.yaml")
	if err != nil {
		t.Fatal(err)
	}
	var m struct {
		APIVersion    string `json:"apiVersion"`
		Kind          string `json:"kind"`
		ReleaseSeries []struct {
			Major, Minor int
			Contract     string
		} `json:"releaseSeries"`
	}
	if err := yaml.UnmarshalStrict(raw, &m); err != nil {
		t.Fatal(err)
	}
	if m.APIVersion != "clusterctl.cluster.x-k8s.io/v1alpha3" || m.Kind != "Metadata" || len(m.ReleaseSeries) != 1 ||
		m.ReleaseSeries[0].Contract != "v1beta2" || m.ReleaseSeries[0].Minor != 1 {
		t.Fatalf("%+v", m)
	}
}
