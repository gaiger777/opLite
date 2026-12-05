package orbclient

import (
	"encoding/json"
	"errors"
	"fmt"
	"strings"
)

// Error codes the components act on (the server's ErrorBody.code).
const (
	CodeNotFound            = "not_found"
	CodeForbidden           = "forbidden"
	CodeFenceViolation      = "fence_violation"
	CodeNameTaken           = "name_taken"
	CodeAlreadyExists       = "already_exists"
	CodeClusterUpgrading    = "cluster_upgrading"
	CodeVolumeInUse         = "volume_in_use"
	CodeVolumeHasSnapshots  = "volume_has_snapshots"
	CodeVolumeHasClones     = "volume_has_clones"
	CodeVolumeInSnapshot    = "volume_in_snapshot"
	CodeVolumeIsTemplate    = "volume_is_template"
	CodeVolumeNotReady      = "volume_not_ready"
	CodeSnapshotNotReady    = "snapshot_not_ready"
	CodeSnapshotUnsupported = "snapshot_unsupported"
	CodeHotplugUnavailable  = "hotplug_unavailable"
	CodeVMBusy              = "vm_busy"
	CodeVMRunning           = "vm_running"
	CodeRevisionMismatch    = "revision_mismatch"
	CodeQuotaExceeded       = "quota_exceeded"
	CodeNoCapacity          = "no_capacity"
	CodeInsufficientStorage = "insufficient_storage"
	CodeInvalidRequest      = "invalid_request"
	CodeTokenExpired        = "token_expired"
	CodeNoQuorum            = "cluster_no_quorum"
	CodeNotLeader           = "not_leader"
	CodeUnauthorized        = "unauthorized"
)

// Error is an API error answer ({code, message, details}) with its HTTP status.
type Error struct {
	Status  int             `json:"-"`
	Code    string          `json:"code"`
	Message string          `json:"message"`
	Details json.RawMessage `json:"details,omitempty"`
}

func (e *Error) Error() string {
	if e.Code != "" {
		return fmt.Sprintf("%s (%d %s)", e.Message, e.Status, e.Code)
	}
	return fmt.Sprintf("%s (%d)", e.Message, e.Status)
}

// TransportError is a request that got no HTTP answer (connection refused, TLS, timeout).
type TransportError struct{ Err error }

func (e *TransportError) Error() string { return "cannot reach Orbivisor: " + e.Err.Error() }
func (e *TransportError) Unwrap() error { return e.Err }

// TaskError is a Task that ended failed.
type TaskError struct {
	ID      string
	Op      string
	Message string
	// Code is the Task's failure code (status.failure.code) when it has one.
	Code string
}

func (e *TaskError) Error() string {
	msg := e.Message
	if msg == "" {
		msg = "the task failed"
	}
	return fmt.Sprintf("task %s (%s): %s", e.ID, e.Op, msg)
}

// NameConflictError is a create whose name an object of a different shape (labels, size, pool,
// source) already has: CSI ALREADY_EXISTS, CAPI condition NameConflict (design §7.8).
type NameConflictError struct {
	Kind, Name, Reason string
}

func (e *NameConflictError) Error() string {
	return fmt.Sprintf("%s %q already exists with a different %s", e.Kind, e.Name, e.Reason)
}

// MissingFeaturesError is a server (or a cluster in a rolling upgrade) without features a component
// needs.
type MissingFeaturesError struct {
	Version string
	Missing []string
}

func (e *MissingFeaturesError) Error() string {
	return fmt.Sprintf("the Orbivisor cluster (version %s) does not support %s yet; upgrade every node first",
		e.Version, strings.Join(e.Missing, ", "))
}

// APIError returns err's *Error (or nil).
func APIError(err error) *Error {
	var e *Error
	if errors.As(err, &e) {
		return e
	}
	return nil
}

// HasCode reports whether err is an API error with one of codes.
func HasCode(err error, codes ...string) bool {
	e := APIError(err)
	if e == nil {
		return false
	}
	for _, c := range codes {
		if e.Code == c {
			return true
		}
	}
	return false
}

// IsNotFound reports a 404 (gone, or not visible to this token).
func IsNotFound(err error) bool {
	e := APIError(err)
	return e != nil && e.Status == 404
}

// IsForbidden reports a 403 (no permission or outside the token's fence).
func IsForbidden(err error) bool {
	e := APIError(err)
	return e != nil && e.Status == 403
}
