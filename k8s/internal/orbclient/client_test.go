package orbclient

import (
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"fmt"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"
)

// fake is a scripted API: handlers by "METHOD /path" (path under /api/v1); every request is recorded.
type fake struct {
	mu       sync.Mutex
	handlers map[string]http.HandlerFunc
	seen     []*http.Request
}

func (f *fake) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	f.seen = append(f.seen, r)
	h := f.handlers[r.Method+" "+strings.TrimPrefix(r.URL.Path, "/api/v1")]
	f.mu.Unlock()
	if h == nil {
		writeJSON(w, 404, map[string]string{"code": "not_found", "message": "no route " + r.URL.Path})
		return
	}
	h(w, r)
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func reply(status int, v any) http.HandlerFunc {
	return func(w http.ResponseWriter, _ *http.Request) { writeJSON(w, status, v) }
}

func newFake(t *testing.T, handlers map[string]http.HandlerFunc) (*fake, *Client, *httptest.Server) {
	t.Helper()
	f := &fake{handlers: handlers}
	srv := httptest.NewTLSServer(f)
	t.Cleanup(srv.Close)
	ca := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: srv.Certificate().Raw}))
	c, err := New(Config{URL: srv.URL, Token: "secret", CAPEM: ca, Component: "csi", Version: "1.2.3"})
	if err != nil {
		t.Fatal(err)
	}
	c.Poll = time.Millisecond
	return f, c, srv
}

func task(id, state string) map[string]any {
	return map[string]any{"id": id, "spec": map[string]any{"op": map[string]any{"kind": "volume-create"}, "target": "v1"},
		"status": map[string]any{"state": state}}
}

func TestHeadersAndErrors(t *testing.T) {
	f, c, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /volumes/x": reply(403, map[string]string{"code": "fence_violation", "message": "outside the fence"}),
		"GET /volumes/y": reply(409, map[string]string{"code": "cluster_upgrading", "message": "upgrade"}),
		"GET /volumes/z": func(w http.ResponseWriter, _ *http.Request) {
			w.WriteHeader(502)
			_, _ = w.Write([]byte("bad gateway"))
		},
	})
	ctx := context.Background()
	_, err := c.Volume(ctx, "x")
	if !IsForbidden(err) || !HasCode(err, CodeFenceViolation) || IsNotFound(err) {
		t.Fatalf("%v", err)
	}
	_, err = c.Volume(ctx, "y")
	if e := APIError(err); e == nil || e.Status != 409 || e.Code != CodeClusterUpgrading {
		t.Fatalf("%v", err)
	}
	_, err = c.Volume(ctx, "z")
	if e := APIError(err); e == nil || e.Status != 502 || e.Message != "bad gateway" {
		t.Fatalf("%v", err)
	}
	_, err = c.Volume(ctx, "missing")
	if !IsNotFound(err) || !HasCode(err, CodeNotFound) {
		t.Fatalf("%v", err)
	}
	r := f.seen[0]
	if r.Header.Get("Authorization") != "Bearer secret" || r.Header.Get("Orbivisor-Client") != "orbivisor-csi/1.2.3" {
		t.Fatalf("headers %v", r.Header)
	}
	if c.Agent() != "orbivisor-csi/1.2.3" {
		t.Fatal(c.Agent())
	}
}

func TestTransportErrorsAreTyped(t *testing.T) {
	c, err := New(Config{URL: "https://127.0.0.1:1", Token: "t", HTTPTimeout: time.Second})
	if err != nil {
		t.Fatal(err)
	}
	_, err = c.Volume(context.Background(), "v")
	var te *TransportError
	if !errors.As(err, &te) {
		t.Fatalf("%T %v", err, err)
	}
}

func TestConfigChecks(t *testing.T) {
	for _, cfg := range []Config{
		{URL: "ftp://x", Token: "t"},
		{URL: "https://x", Token: ""},
		{URL: "https://x", Token: "t", CAFingerprint: "sha256:12"},
		{URL: "https://x", Token: "t", CAPEM: "nope"},
	} {
		if _, err := New(cfg); err == nil {
			t.Errorf("%+v accepted", cfg)
		}
	}
}

// The CA is read from /cluster/ca and accepted only with the pinned fingerprint.
func TestCAFingerprintPinning(t *testing.T) {
	var srv *httptest.Server
	srv = httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/api/v1/cluster/ca" {
			_, _ = w.Write(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: srv.Certificate().Raw}))
			return
		}
		writeJSON(w, 200, map[string]any{"name": "lab", "version": "1.0", "features": []string{"disk-attach"}})
	}))
	defer srv.Close()
	sum := sha256.Sum256(srv.Certificate().Raw)
	good := "sha256:" + hex.EncodeToString(sum[:])
	c, err := New(Config{URL: srv.URL, Token: "t", CAFingerprint: strings.ToUpper(good[7:])})
	if err != nil {
		t.Fatal(err)
	}
	if _, err := c.Features(context.Background()); err != nil {
		t.Fatal(err)
	}
	bad := "sha256:" + strings.Repeat("00", 32)
	if _, err := New(Config{URL: srv.URL, Token: "t", CAFingerprint: bad}); err == nil || !strings.Contains(err.Error(), "fingerprint") {
		t.Fatalf("%v", err)
	}
	// Without a CA the system roots do not know the test CA.
	c, _ = New(Config{URL: srv.URL, Token: "t"})
	if _, err := c.Features(context.Background()); err == nil {
		t.Fatal("unverified server accepted")
	}
	two := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: srv.Certificate().Raw}))
	if _, err := Fingerprint(two + two); err == nil {
		t.Fatal("bundle accepted")
	}
}

func TestRequireFeatures(t *testing.T) {
	_, c, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /cluster/features": reply(200, map[string]any{"name": "lab", "version": "1.4.0",
			"features": []string{FeatureDiskIDs, FeatureDiskAttach}}),
	})
	f, err := c.RequireFeatures(context.Background(), FeatureDiskIDs, FeatureDiskAttach)
	if err != nil || f.Name != "lab" {
		t.Fatal(f, err)
	}
	_, err = c.RequireFeatures(context.Background(), FeatureDiskAttach, FeatureVolumeSnapshots, FeatureK8sIntegration)
	var m *MissingFeaturesError
	if !errors.As(err, &m) || strings.Join(m.Missing, ",") != "volume-snapshots,k8s-integration" || m.Version != "1.4.0" {
		t.Fatalf("%v", err)
	}
	// A server older than plan 88 has no /cluster/features.
	_, old, _ := newFake(t, map[string]http.HandlerFunc{"GET /version": reply(200, map[string]string{"version": "1.3.0"})})
	_, err = old.RequireFeatures(context.Background(), FeatureDiskAttach)
	if !errors.As(err, &m) || m.Version != "1.3.0" || !strings.Contains(err.Error(), "disk-attach") {
		t.Fatalf("%v", err)
	}
}

func TestWaitTask(t *testing.T) {
	polls := 0
	msg := "the guest did not release it"
	_, c, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /tasks/ok": func(w http.ResponseWriter, _ *http.Request) {
			polls++
			state := "running"
			if polls > 2 {
				state = "succeeded"
			}
			writeJSON(w, 200, task("ok", state))
		},
		"GET /tasks/bad": func(w http.ResponseWriter, _ *http.Request) {
			tk := task("bad", "failed")
			tk["status"].(map[string]any)["error"] = msg
			tk["status"].(map[string]any)["failure"] = map[string]any{"code": "detach_timeout"}
			writeJSON(w, 200, tk)
		},
		"GET /tasks/slow": reply(200, task("slow", "running")),
	})
	if _, err := c.WaitTask(context.Background(), "ok"); err != nil || polls != 3 {
		t.Fatal(err, polls)
	}
	_, err := c.WaitTask(context.Background(), "bad")
	var te *TaskError
	if !errors.As(err, &te) || te.Message != msg || te.Code != "detach_timeout" || te.Op != "volume-create" {
		t.Fatalf("%v", err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer cancel()
	_, err = c.WaitTask(ctx, "slow")
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("%v", err)
	}
}

// A create that meets an existing name reads it: the same volume is waited for, another is a
// NameConflictError; a 409 race re-reads.
func TestCreateVolumeIsIdempotentByName(t *testing.T) {
	vol := func(phase string, size uint64) map[string]any {
		return map[string]any{"id": "v1", "name": "pvc-1", "labels": map[string]string{"csi.orbivisor.io/pv": "pvc-1"},
			"spec": map[string]any{"pool": "local", "size_bytes": size, "format": "qcow2"}, "status": map[string]any{"phase": phase}}
	}
	reads := 0
	f, c, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /volumes/pvc-1": func(w http.ResponseWriter, _ *http.Request) {
			writeJSON(w, 200, vol("pending", 1<<30))
		},
		"GET /volumes/v1": func(w http.ResponseWriter, _ *http.Request) {
			reads++
			writeJSON(w, 200, vol("ready", 1<<30))
		},
	})
	same := func(v *Volume) string {
		if v.Spec.SizeBytes != 1<<30 {
			return "size"
		}
		return ""
	}
	req := CreateVolumeRequest{Name: "pvc-1", Spec: VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"}}
	v, err := c.CreateVolume(context.Background(), req, same)
	if err != nil || v.Status.Phase != VolumeReady || reads != 1 {
		t.Fatal(v, err, reads)
	}
	for _, r := range f.seen {
		if r.Method == "POST" {
			t.Fatal("posted although the volume exists")
		}
	}
	req.Spec.SizeBytes = 2 << 30
	_, err = c.CreateVolume(context.Background(), req, func(v *Volume) string {
		if v.Spec.SizeBytes != 2<<30 {
			return "size"
		}
		return ""
	})
	var nc *NameConflictError
	if !errors.As(err, &nc) || nc.Reason != "size" {
		t.Fatalf("%v", err)
	}

	// Race: GET says missing, POST says name_taken, the second GET finds it.
	gets := 0
	_, c2, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /volumes/pvc-2": func(w http.ResponseWriter, _ *http.Request) {
			gets++
			if gets == 1 {
				writeJSON(w, 404, map[string]string{"code": "not_found", "message": "no"})
				return
			}
			v := vol("ready", 1<<30)
			v["name"] = "pvc-2"
			writeJSON(w, 200, v)
		},
		"POST /volumes": reply(409, map[string]string{"code": "name_taken", "message": "taken"}),
	})
	req = CreateVolumeRequest{Name: "pvc-2", Spec: VolumeSpec{Pool: "local", SizeBytes: 1 << 30}}
	if v, err := c2.CreateVolume(context.Background(), req, same); err != nil || v.Name != "pvc-2" {
		t.Fatal(v, err)
	}

	// A name taken by a volume this token cannot see.
	_, c3, _ := newFake(t, map[string]http.HandlerFunc{
		"POST /volumes": reply(409, map[string]string{"code": "name_taken", "message": "taken"}),
	})
	_, err = c3.CreateVolume(context.Background(), req, same)
	if !errors.As(err, &nc) || nc.Reason != "owner" {
		t.Fatalf("%v", err)
	}
}

func TestCreateVolumePostsAndWaits(t *testing.T) {
	var body map[string]any
	_, c, _ := newFake(t, map[string]http.HandlerFunc{
		"POST /volumes": func(w http.ResponseWriter, r *http.Request) {
			_ = json.NewDecoder(r.Body).Decode(&body)
			writeJSON(w, 202, task("t1", "pending"))
		},
		"GET /tasks/t1": reply(200, task("t1", "succeeded")),
		"GET /volumes/v1": reply(200, map[string]any{"id": "v1", "name": "pvc-3",
			"spec": map[string]any{"pool": "local", "size_bytes": 1 << 30, "format": "qcow2"}, "status": map[string]any{"phase": "ready"}}),
	})
	req := CreateVolumeRequest{Name: "pvc-3", Labels: map[string]string{"a": "b"},
		Spec: VolumeSpec{Pool: "local", SizeBytes: 1 << 30, Format: "qcow2"}, Source: &VolumeSource{Snapshot: "s1"}}
	v, err := c.CreateVolume(context.Background(), req, func(*Volume) string { return "" })
	if err != nil || v.ID != "v1" {
		t.Fatal(v, err)
	}
	if body["source"].(map[string]any)["snapshot"] != "s1" || body["labels"].(map[string]any)["a"] != "b" {
		t.Fatal(body)
	}
	if _, ok := body["source"].(map[string]any)["volume"]; ok {
		t.Fatal("empty source volume sent")
	}
}

func TestDeletesAndDetachAreIdempotent(t *testing.T) {
	_, c, _ := newFake(t, map[string]http.HandlerFunc{
		"DELETE /vms/vm1/disks/v1": func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(204) },
		"DELETE /vms/vm1/disks/v2": reply(200, map[string]any{"disk": map[string]any{"volume": "v2", "bus": "scsi"}, "task": "t2"}),
		"GET /tasks/t2":            reply(200, task("t2", "succeeded")),
	})
	ctx := context.Background()
	if err := c.DeleteVolume(ctx, "gone"); err != nil {
		t.Fatal(err)
	}
	if err := c.DeleteSnapshot(ctx, "gone"); err != nil {
		t.Fatal(err)
	}
	if err := c.DetachDisk(ctx, "vm1", "v1"); err != nil {
		t.Fatal(err)
	}
	if err := c.DetachDisk(ctx, "vm1", "v2"); err != nil {
		t.Fatal(err)
	}
	if err := c.DetachDisk(ctx, "nosuchvm", "v1"); !IsNotFound(err) {
		t.Fatal(err)
	}
}

func TestLabelFilteredLists(t *testing.T) {
	f, c, _ := newFake(t, map[string]http.HandlerFunc{
		"GET /volumes": reply(200, map[string]any{"revision": 1, "items": []map[string]any{{"id": "a", "name": "a"}}}),
	})
	l, err := c.Volumes(context.Background(), map[string]string{"k8s.orbivisor.io/cluster": "c1", "a": "b=c"})
	if err != nil || len(l) != 1 {
		t.Fatal(l, err)
	}
	q := f.seen[0].URL.Query()["label"]
	if strings.Join(q, "|") != "a=b=c|k8s.orbivisor.io/cluster=c1" {
		t.Fatal(q)
	}
	if LabelQuery(nil) != nil {
		t.Fatal("empty filter")
	}
}

func TestPage(t *testing.T) {
	id := func(n int) string { return fmt.Sprintf("00000000-0000-7000-8000-%012d", n) }
	items := []string{id(0), id(1), id(2), id(3), id(4)}
	key := func(s string) string { return s }
	p, next, err := Page(items, key, "", 2)
	if err != nil || len(p) != 2 || next != id(1) {
		t.Fatal(p, next, err)
	}
	p, next, _ = Page(items, key, next, 2)
	if p[0] != id(2) || next != id(3) {
		t.Fatal(p, next)
	}
	// The last item of the page is deleted and a new one made: the token still works.
	after := []string{id(0), id(1), id(2), id(4), id(5)}
	p, next, _ = Page(after, key, id(3), 2)
	if len(p) != 2 || p[0] != id(4) || p[1] != id(5) || next != "" {
		t.Fatal(p, next)
	}
	if p, next, _ = Page(after, key, id(5), 2); len(p) != 0 || next != "" {
		t.Fatal(p, next)
	}
	if p, next, _ = Page(items, key, "", 0); len(p) != 5 || next != "" {
		t.Fatal(p, next)
	}
	for _, bad := range []string{"x", "2", "0000000A-0000-7000-8000-000000000001"} {
		if _, _, err := Page(items, key, bad, 2); !errors.Is(err, ErrBadPageToken) {
			t.Errorf("%q: %v", bad, err)
		}
	}
	unsorted := []string{id(3), id(1), id(2)}
	SortByID(unsorted, key)
	if unsorted[0] != id(1) || unsorted[2] != id(3) {
		t.Fatal(unsorted)
	}
}

func TestPoolKinds(t *testing.T) {
	var p Pool
	for kind, want := range map[string][2]bool{
		"dir": {false, false}, "nfs": {true, false}, "cephfs": {true, false}, "rbd": {true, true}, "lvm-thin": {false, true}, "zfs": {false, true}, "lvm-shared": {true, true},
	} {
		p.Spec.Backend.Kind = kind
		p.Spec.Shared = false
		if p.IsShared() != want[0] || p.IsBlock() != want[1] {
			t.Errorf("%s: shared %v block %v", kind, p.IsShared(), p.IsBlock())
		}
	}
	p.Spec.Backend.Kind = "dir"
	p.Spec.Shared = true
	if !p.IsShared() {
		t.Error("shared dir")
	}
}

func selfSigned(t *testing.T) string {
	t.Helper()
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	ca := &x509.Certificate{SerialNumber: big.NewInt(1), IsCA: true, BasicConstraintsValid: true}
	der, err := x509.CreateCertificate(rand.Reader, ca, ca, &key.PublicKey, key)
	if err != nil {
		t.Fatal(err)
	}
	return string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der}))
}

// While the cluster replaces its CA, a client with both fingerprints trusts both CAs; a next CA that is
// not pinned is not trusted.
func TestTwoFingerprints(t *testing.T) {
	oldCA, newCA := selfSigned(t), selfSigned(t)
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/api/v1/cluster/ca":
			_, _ = w.Write([]byte(oldCA))
		case "/api/v1/cluster/ca/next":
			_, _ = w.Write([]byte(newCA))
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()
	oldFP, _ := Fingerprint(oldCA)
	newFP, _ := Fingerprint(newCA)
	other := "sha256:" + strings.Repeat("00", 32)
	for list, want := range map[string]string{
		oldFP: oldCA, oldFP + "," + other: oldCA, newFP + ", " + oldFP: oldCA + newCA, newFP: "", other: "",
	} {
		pins, err := parseFingerprints(list)
		if err != nil {
			t.Fatal(err)
		}
		got, err := pinnedCA(srv.URL, pins, time.Minute)
		if got != want || (err == nil) != (want != "") {
			t.Fatalf("%s: %q %v", list, got, err)
		}
	}
	if _, err := parseFingerprints(oldFP + ","); err == nil {
		t.Fatal("empty fingerprint accepted")
	}
}
