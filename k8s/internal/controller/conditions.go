package controller

import (
	"errors"

	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	"sigs.k8s.io/cluster-api/util/conditions"

	infrav1 "github.com/gaiger777/opLite/k8s/api/v1alpha1"
	"github.com/gaiger777/opLite/k8s/internal/orbclient"
)

// reason is the condition reason of an error: OrbivisorTooOld for missing features, CredentialsError
// for a bad Secret or a refused token, NameConflict, else OrbivisorError.
func reason(err error) string {
	var missing *orbclient.MissingFeaturesError
	var cred *errCredentials
	var conflict *orbclient.NameConflictError
	switch {
	case errors.As(err, &missing):
		return infrav1.OrbivisorTooOldReason
	case errors.As(err, &cred), orbclient.HasCode(err, orbclient.CodeUnauthorized, orbclient.CodeTokenExpired):
		return infrav1.CredentialsErrorReason
	case errors.As(err, &conflict):
		return infrav1.NameConflictReason
	}
	return infrav1.OrbivisorErrorReason
}

// setFalse sets condition t (and Ready, when t is not Ready) to False with reason and message.
func setFalse(obj conditions.Setter, t, reason, message string) {
	conditions.Set(obj, metav1.Condition{Type: t, Status: metav1.ConditionFalse, Reason: reason, Message: message})
	if t != infrav1.ReadyCondition {
		conditions.Set(obj, metav1.Condition{Type: infrav1.ReadyCondition, Status: metav1.ConditionFalse, Reason: reason, Message: message})
	}
}

// setTrue sets condition t to True.
func setTrue(obj conditions.Setter, t, reason string) {
	conditions.Set(obj, metav1.Condition{Type: t, Status: metav1.ConditionTrue, Reason: reason})
}
