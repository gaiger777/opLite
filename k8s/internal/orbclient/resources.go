package orbclient

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"slices"
	"sort"
	"time"
)

// Volume phases, snapshot states and Task states.
const (
	VolumePending    = "pending"
	VolumeReady      = "ready"
	SnapshotCreating = "creating"
	SnapshotReady    = "ready"
	SnapshotFailed   = "failed"
	TaskSucceeded    = "succeeded"
	TaskFailed       = "failed"
)

// Features the Kubernetes components need (crates/orbivisor-types/src/node.rs).
const (
	FeatureDiskIDs         = "disk-ids"
	FeatureDiskAttach      = "disk-attach"
	FeatureVolumeSnapshots = "volume-snapshots"
	FeatureK8sIntegration  = "k8s-integration"
)

// Volume is a volume resource.
type Volume struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   VolumeSpec        `json:"spec"`
	Status VolumeStatus      `json:"status"`
}

// VolumeSpec is a volume's spec.
type VolumeSpec struct {
	Pool      string `json:"pool"`
	SizeBytes uint64 `json:"size_bytes"`
	// Format is qcow2 or raw.
	Format  string `json:"format"`
	Content string `json:"content,omitempty"`
	Base    string `json:"base,omitempty"`
}

// VolumeStatus is a volume's status.
type VolumeStatus struct {
	Phase string `json:"phase"`
	// Node is the node that holds a node-local volume.
	Node *string `json:"node,omitempty"`
}

// VolumeSource is where a new volume's contents come from (one of the two).
type VolumeSource struct {
	Snapshot string `json:"snapshot,omitempty"`
	Volume   string `json:"volume,omitempty"`
}

// CreateVolumeRequest is POST /volumes.
type CreateVolumeRequest struct {
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   VolumeSpec        `json:"spec"`
	Source *VolumeSource     `json:"source,omitempty"`
}

// VolumeSnapshot is a volume snapshot resource.
type VolumeSnapshot struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   struct {
		Volume string `json:"volume"`
	} `json:"spec"`
	Status struct {
		State     string  `json:"state"`
		SizeBytes *uint64 `json:"size_bytes,omitempty"`
		CreatedAt *int64  `json:"created_at,omitempty"`
		Error     string  `json:"error,omitempty"`
	} `json:"status"`
}

// CreateSnapshotRequest is POST /volume-snapshots.
type CreateSnapshotRequest struct {
	Name   string            `json:"name"`
	Volume string            `json:"volume"`
	Labels map[string]string `json:"labels,omitempty"`
}

// Disk is one VM disk (DiskSpec).
type Disk struct {
	Volume   string `json:"volume"`
	Bus      string `json:"bus"`
	Serial   string `json:"serial,omitempty"`
	WWN      string `json:"wwn,omitempty"`
	ReadOnly bool   `json:"read_only,omitempty"`
}

// AttachRequest is POST /vms/{key}/disks. Serial and WWN left empty are filled by the server with the
// naming rule.
type AttachRequest struct {
	Volume   string `json:"volume"`
	Bus      string `json:"bus,omitempty"`
	Serial   string `json:"serial,omitempty"`
	WWN      string `json:"wwn,omitempty"`
	ReadOnly bool   `json:"read_only,omitempty"`
}

// DiskChange is the answer of attach and detach.
type DiskChange struct {
	Disk Disk   `json:"disk"`
	Task string `json:"task,omitempty"`
}

// VM is the part of a VM resource the components read.
type VM struct {
	ID     string            `json:"id"`
	Name   string            `json:"name"`
	Labels map[string]string `json:"labels,omitempty"`
	Spec   struct {
		Disks []Disk `json:"disks,omitempty"`
	} `json:"spec"`
	Status struct {
		Phase string  `json:"phase"`
		Node  *string `json:"node,omitempty"`
	} `json:"status"`
}

// Pool is a storage pool resource.
type Pool struct {
	ID   string `json:"id"`
	Name string `json:"name"`
	Spec struct {
		Backend struct {
			Kind string `json:"kind"`
		} `json:"backend"`
		Shared bool     `json:"shared,omitempty"`
		Nodes  []string `json:"nodes,omitempty"`
	} `json:"spec"`
	Status struct {
		TotalBytes     *uint64 `json:"total_bytes,omitempty"`
		AvailableBytes *uint64 `json:"available_bytes,omitempty"`
	} `json:"status"`
}

// IsShared reports whether every node reaches the pool's volumes (RBD, NFS, CephFS, shared LVM, or a dir pool
// marked shared). Other pools hold a volume on one node.
func (p *Pool) IsShared() bool {
	switch p.Spec.Backend.Kind {
	case "rbd", "nfs", "cephfs", "lvm-shared":
		return true
	}
	return p.Spec.Shared
}

// IsBlock reports whether the pool stores raw block volumes (LVM, ZFS, RBD); file pools use qcow2.
func (p *Pool) IsBlock() bool {
	switch p.Spec.Backend.Kind {
	case "dir", "nfs", "cephfs":
		return false
	}
	return true
}

// Task is a Task resource.
type Task struct {
	ID   string `json:"id"`
	Spec struct {
		Op struct {
			Kind string `json:"kind"`
		} `json:"op"`
		Target string `json:"target"`
	} `json:"spec"`
	Status struct {
		State   string  `json:"state"`
		Error   *string `json:"error,omitempty"`
		Failure *struct {
			Code string `json:"code"`
		} `json:"failure,omitempty"`
	} `json:"status"`
}

// ClusterFeatures is GET /cluster/features.
type ClusterFeatures struct {
	Name     string   `json:"name"`
	Version  string   `json:"version"`
	Features []string `json:"features"`
}

// Features reads the cluster's name, version and the features every node supports.
func (c *Client) Features(ctx context.Context) (*ClusterFeatures, error) {
	var f ClusterFeatures
	if err := c.Get(ctx, "/cluster/features", nil, &f); err != nil {
		return nil, err
	}
	return &f, nil
}

// RequireFeatures reads the cluster features and returns a *MissingFeaturesError when some of want
// are missing (an older server, or a rolling upgrade). A server without /cluster/features at all is
// older than plan 88 and lacks all of them.
func (c *Client) RequireFeatures(ctx context.Context, want ...string) (*ClusterFeatures, error) {
	f, err := c.Features(ctx)
	if IsNotFound(err) {
		var v struct {
			Version string `json:"version"`
		}
		_ = c.Get(ctx, "/version", nil, &v)
		return nil, &MissingFeaturesError{Version: v.Version, Missing: want}
	}
	if err != nil {
		return nil, err
	}
	var missing []string
	for _, w := range want {
		if !slices.Contains(f.Features, w) {
			missing = append(missing, w)
		}
	}
	if len(missing) > 0 {
		return f, &MissingFeaturesError{Version: f.Version, Missing: missing}
	}
	return f, nil
}

// WaitTask polls a Task until it ends or ctx ends. A failed Task is a *TaskError.
func (c *Client) WaitTask(ctx context.Context, id string) (*Task, error) {
	for {
		var t Task
		if err := c.Get(ctx, "/tasks/"+seg(id), nil, &t); err != nil {
			return nil, err
		}
		switch t.Status.State {
		case TaskSucceeded:
			return &t, nil
		case TaskFailed:
			e := &TaskError{ID: id, Op: t.Spec.Op.Kind}
			if t.Status.Error != nil {
				e.Message = *t.Status.Error
			}
			if t.Status.Failure != nil {
				e.Code = t.Status.Failure.Code
			}
			return &t, e
		}
		select {
		case <-ctx.Done():
			return &t, fmt.Errorf("waiting for task %s (%s): %w", id, t.Spec.Op.Kind, ctx.Err())
		case <-time.After(c.Poll):
		}
	}
}

// Volume reads one volume (id or name).
func (c *Client) Volume(ctx context.Context, key string) (*Volume, error) {
	var v Volume
	if err := c.Get(ctx, "/volumes/"+seg(key), nil, &v); err != nil {
		return nil, err
	}
	return &v, nil
}

// Volumes lists the volumes with all these labels.
func (c *Client) Volumes(ctx context.Context, labels map[string]string) ([]Volume, error) {
	var l list[Volume]
	if err := c.Get(ctx, "/volumes", LabelQuery(labels), &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// CreateVolume makes a volume and waits until it is ready; it is idempotent by name (design §7.8). When
// a volume with the name exists (also on a 409 name_taken race), differs is asked how it differs from
// what was wanted: "" means it is the same volume (its creation is waited for), anything else is a
// *NameConflictError naming that difference.
func (c *Client) CreateVolume(ctx context.Context, req CreateVolumeRequest, differs func(*Volume) string) (*Volume, error) {
	for attempt := 0; ; attempt++ {
		v, err := c.Volume(ctx, req.Name)
		if err == nil {
			if reason := differs(v); reason != "" {
				return nil, &NameConflictError{Kind: "volume", Name: req.Name, Reason: reason}
			}
			return c.waitVolumeReady(ctx, v)
		}
		if !IsNotFound(err) {
			return nil, err
		}
		var t Task
		_, err = c.do(ctx, http.MethodPost, "/volumes", nil, req, &t)
		if HasCode(err, CodeNameTaken, CodeAlreadyExists) && attempt == 0 {
			continue
		}
		if HasCode(err, CodeNameTaken, CodeAlreadyExists) {
			// Taken by a volume this token cannot see.
			return nil, &NameConflictError{Kind: "volume", Name: req.Name, Reason: "owner"}
		}
		if err != nil {
			return nil, err
		}
		if _, err := c.WaitTask(ctx, t.ID); err != nil {
			return nil, err
		}
		return c.Volume(ctx, t.Spec.Target)
	}
}

// waitVolumeReady polls a pending volume (its create Task runs) until it is ready. A volume whose
// creation failed is deleted by the server: that is an error the caller retries.
func (c *Client) waitVolumeReady(ctx context.Context, v *Volume) (*Volume, error) {
	for v.Status.Phase != VolumeReady {
		select {
		case <-ctx.Done():
			return nil, fmt.Errorf("waiting for volume %s: %w", v.Name, ctx.Err())
		case <-time.After(c.Poll):
		}
		next, err := c.Volume(ctx, v.ID)
		if IsNotFound(err) {
			return nil, fmt.Errorf("volume %s was not created (its task failed); try again", v.Name)
		}
		if err != nil {
			return nil, err
		}
		v = next
	}
	return v, nil
}

// DeleteVolume deletes a volume and waits for its Task. A missing volume is not an error.
func (c *Client) DeleteVolume(ctx context.Context, key string) error {
	var t Task
	_, err := c.do(ctx, http.MethodDelete, "/volumes/"+seg(key), nil, nil, &t)
	if IsNotFound(err) {
		return nil
	}
	if err != nil {
		return err
	}
	return c.waitDeleted(ctx, t.ID, func() error { _, err := c.Volume(ctx, key); return err })
}

// waitDeleted waits for a delete Task. The Task of a deleted object belongs to that object, so a token
// without root rights stops seeing the Task once the object is gone: then (and only then) the delete
// is done — while the object still exists its Task stays readable with its error.
func (c *Client) waitDeleted(ctx context.Context, task string, read func() error) error {
	_, err := c.WaitTask(ctx, task)
	if !IsNotFound(err) {
		return err
	}
	for {
		switch err := read(); {
		case IsNotFound(err):
			return nil
		case err != nil:
			return err
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("waiting for task %s: %w", task, ctx.Err())
		case <-time.After(c.Poll):
		}
		if _, err := c.WaitTask(ctx, task); !IsNotFound(err) {
			return err
		}
	}
}

// ResizeVolume grows a volume to size bytes (a multiple of 512, larger than now) and waits.
func (c *Client) ResizeVolume(ctx context.Context, key string, size uint64) error {
	var t Task
	if _, err := c.do(ctx, http.MethodPost, "/volumes/"+seg(key)+"/resize", nil,
		map[string]uint64{"size_bytes": size}, &t); err != nil {
		return err
	}
	_, err := c.WaitTask(ctx, t.ID)
	return err
}

// AttachDisk attaches a volume to a VM (idempotent on the server: the same volume on the same VM is
// 200 with the running Task) and waits for the hotplug Task of a running VM.
func (c *Client) AttachDisk(ctx context.Context, vm string, req AttachRequest) (*Disk, error) {
	var ch DiskChange
	if _, err := c.do(ctx, http.MethodPost, "/vms/"+seg(vm)+"/disks", nil, req, &ch); err != nil {
		return nil, err
	}
	if ch.Task != "" {
		if _, err := c.WaitTask(ctx, ch.Task); err != nil {
			return nil, err
		}
	}
	return &ch.Disk, nil
}

// DetachDisk detaches a volume from a VM and waits for the hotplug Task. A volume that is not
// attached (204) is not an error; a missing VM is IsNotFound.
func (c *Client) DetachDisk(ctx context.Context, vm, volume string) error {
	var ch DiskChange
	status, err := c.do(ctx, http.MethodDelete, "/vms/"+seg(vm)+"/disks/"+seg(volume), nil, nil, &ch)
	if err != nil || status == http.StatusNoContent || ch.Task == "" {
		return err
	}
	_, err = c.WaitTask(ctx, ch.Task)
	return err
}

// VM reads one VM (id or name).
func (c *Client) VM(ctx context.Context, key string) (*VM, error) {
	var v VM
	if err := c.Get(ctx, "/vms/"+seg(key), nil, &v); err != nil {
		return nil, err
	}
	return &v, nil
}

// VMs lists the VMs with all these labels.
func (c *Client) VMs(ctx context.Context, labels map[string]string) ([]VM, error) {
	var l list[VM]
	if err := c.Get(ctx, "/vms", LabelQuery(labels), &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// DiskUsers maps each volume name in the VMs' disks to the ids of the VMs that have it (the server
// keeps attachments in VM specs only — DiskSpec.volume is the volume name).
func DiskUsers(vms []VM) map[string][]string {
	out := map[string][]string{}
	for _, vm := range vms {
		for _, d := range vm.Spec.Disks {
			out[d.Volume] = append(out[d.Volume], vm.ID)
		}
	}
	return out
}

// Pool reads one storage pool (id or name).
func (c *Client) Pool(ctx context.Context, key string) (*Pool, error) {
	var p Pool
	if err := c.Get(ctx, "/storage-pools/"+seg(key), nil, &p); err != nil {
		return nil, err
	}
	return &p, nil
}

// Snapshot reads one volume snapshot (id or name).
func (c *Client) Snapshot(ctx context.Context, key string) (*VolumeSnapshot, error) {
	var s VolumeSnapshot
	if err := c.Get(ctx, "/volume-snapshots/"+seg(key), nil, &s); err != nil {
		return nil, err
	}
	return &s, nil
}

// Snapshots lists the volume snapshots with all these labels.
func (c *Client) Snapshots(ctx context.Context, labels map[string]string) ([]VolumeSnapshot, error) {
	var l list[VolumeSnapshot]
	if err := c.Get(ctx, "/volume-snapshots", LabelQuery(labels), &l); err != nil {
		return nil, err
	}
	return l.Items, nil
}

// CreateSnapshot takes a volume snapshot and waits until it is ready, idempotent by name like
// CreateVolume (an existing snapshot of another volume is a *NameConflictError). A snapshot that
// failed earlier is deleted and taken again (the server keeps failed snapshots until deleted).
func (c *Client) CreateSnapshot(ctx context.Context, req CreateSnapshotRequest, volumeID string) (*VolumeSnapshot, error) {
	for attempt := 0; attempt < 3; attempt++ {
		s, err := c.Snapshot(ctx, req.Name)
		if err == nil {
			if s.Spec.Volume != volumeID {
				return nil, &NameConflictError{Kind: "volume snapshot", Name: req.Name, Reason: "volume"}
			}
			s, err = c.waitSnapshot(ctx, s)
			if err != nil || s.Status.State != SnapshotFailed {
				return s, err
			}
			if err := c.DeleteSnapshot(ctx, s.ID); err != nil {
				return nil, err
			}
			continue
		}
		if !IsNotFound(err) {
			return nil, err
		}
		var t Task
		_, err = c.do(ctx, http.MethodPost, "/volume-snapshots", nil, req, &t)
		if HasCode(err, CodeNameTaken, CodeAlreadyExists) {
			continue
		}
		if err != nil {
			return nil, err
		}
		if _, err := c.WaitTask(ctx, t.ID); err != nil {
			return nil, err
		}
		s, err = c.Snapshot(ctx, req.Name)
		if err != nil {
			return nil, err
		}
		if s.Status.State == SnapshotFailed {
			return nil, fmt.Errorf("volume snapshot %s failed: %s", s.Name, s.Status.Error)
		}
		return s, nil
	}
	return nil, &NameConflictError{Kind: "volume snapshot", Name: req.Name, Reason: "owner"}
}

// waitSnapshot polls a creating snapshot until it is ready or failed.
func (c *Client) waitSnapshot(ctx context.Context, s *VolumeSnapshot) (*VolumeSnapshot, error) {
	for s.Status.State == SnapshotCreating {
		select {
		case <-ctx.Done():
			return nil, fmt.Errorf("waiting for volume snapshot %s: %w", s.Name, ctx.Err())
		case <-time.After(c.Poll):
		}
		next, err := c.Snapshot(ctx, s.ID)
		if err != nil {
			return nil, err
		}
		s = next
	}
	return s, nil
}

// DeleteSnapshot deletes a volume snapshot and waits for its Task. A missing one is not an error.
func (c *Client) DeleteSnapshot(ctx context.Context, key string) error {
	var t Task
	_, err := c.do(ctx, http.MethodDelete, "/volume-snapshots/"+seg(key), nil, nil, &t)
	if IsNotFound(err) {
		return nil
	}
	if err != nil {
		return err
	}
	return c.waitDeleted(ctx, t.ID, func() error { _, err := c.Snapshot(ctx, key); return err })
}

// ErrBadPageToken is a page token Page did not make.
var ErrBadPageToken = errors.New("bad page token")

// Page cuts one page out of items (the server lists whole): items are sorted by key (object ids —
// UUIDv7, so newer objects come last), token is the key of the last item of the previous page ("" =
// the start) and max the page size (0 = all). next is the token of the next page, "" at the end. A
// token whose item was deleted meanwhile still works, and objects made between pages show up later.
func Page[T any](items []T, key func(T) string, token string, max int) (page []T, next string, err error) {
	start := 0
	if token != "" {
		if !isUUID(token) {
			return nil, "", ErrBadPageToken
		}
		start = sort.Search(len(items), func(i int) bool { return key(items[i]) > token })
	}
	end := len(items)
	if max > 0 && start+max < end {
		end = start + max
		next = key(items[end-1])
	}
	return items[start:end], next, nil
}

// SortByID sorts items by key (for Page).
func SortByID[T any](items []T, key func(T) string) {
	sort.Slice(items, func(i, j int) bool { return key(items[i]) < key(items[j]) })
}

// isUUID reports a canonical lowercase UUID string.
func isUUID(s string) bool {
	if len(s) != 36 {
		return false
	}
	for i, c := range s {
		switch i {
		case 8, 13, 18, 23:
			if c != '-' {
				return false
			}
		default:
			if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f') {
				return false
			}
		}
	}
	return true
}
