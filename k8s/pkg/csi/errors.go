package csi

import (
	"context"
	"errors"
	"net/http"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// Status turns an error into a gRPC status (design §8.2): API error codes first, then the HTTP
// status class. A status error passes through; nil stays nil.
func Status(err error) error {
	if err == nil {
		return nil
	}
	if _, ok := status.FromError(err); ok {
		return err
	}
	return status.Error(Code(err), err.Error())
}

// Code is the gRPC code of an error.
func Code(err error) codes.Code {
	var (
		nameConflict *orbclient.NameConflictError
		missing      *orbclient.MissingFeaturesError
		transport    *orbclient.TransportError
		task         *orbclient.TaskError
	)
	switch {
	case errors.Is(err, context.DeadlineExceeded):
		return codes.DeadlineExceeded
	case errors.Is(err, context.Canceled):
		return codes.Canceled
	case errors.As(err, &nameConflict):
		return codes.AlreadyExists
	case errors.As(err, &missing), errors.As(err, &transport):
		return codes.Unavailable
	case errors.As(err, &task):
		return codes.Internal
	case errors.Is(err, orbclient.ErrBadPageToken):
		return codes.Aborted
	}
	e := orbclient.APIError(err)
	if e == nil {
		return codes.Internal
	}
	switch e.Code {
	case orbclient.CodeClusterUpgrading, orbclient.CodeNoQuorum, orbclient.CodeNotLeader:
		// a rolling upgrade or a leader change: the CO retries
		return codes.Unavailable
	case orbclient.CodeFenceViolation, orbclient.CodeForbidden:
		return codes.PermissionDenied
	case orbclient.CodeTokenExpired, orbclient.CodeUnauthorized:
		return codes.Unauthenticated
	case orbclient.CodeNameTaken, orbclient.CodeAlreadyExists:
		return codes.AlreadyExists
	case orbclient.CodeHotplugUnavailable, orbclient.CodeQuotaExceeded, orbclient.CodeNoCapacity,
		orbclient.CodeInsufficientStorage:
		return codes.ResourceExhausted
	case orbclient.CodeVMBusy, orbclient.CodeRevisionMismatch:
		return codes.Aborted
	case orbclient.CodeVolumeInUse, orbclient.CodeVolumeHasSnapshots, orbclient.CodeVolumeHasClones,
		orbclient.CodeVolumeInSnapshot, orbclient.CodeVolumeIsTemplate, orbclient.CodeVMRunning,
		orbclient.CodeVolumeNotReady, orbclient.CodeSnapshotNotReady, orbclient.CodeSnapshotUnsupported:
		return codes.FailedPrecondition
	}
	switch {
	case e.Status == http.StatusNotFound:
		return codes.NotFound
	case e.Status == http.StatusForbidden:
		return codes.PermissionDenied
	case e.Status == http.StatusUnauthorized:
		return codes.Unauthenticated
	case e.Status == http.StatusConflict:
		return codes.FailedPrecondition
	case e.Status == http.StatusPreconditionFailed, e.Status == http.StatusTooManyRequests:
		return codes.Aborted
	case e.Status == http.StatusServiceUnavailable, e.Status == http.StatusBadGateway, e.Status == http.StatusGatewayTimeout:
		return codes.Unavailable
	case e.Status >= 400 && e.Status < 500:
		return codes.InvalidArgument
	}
	return codes.Internal
}
