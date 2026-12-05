package v1alpha1

import (
	"context"

	apierrors "k8s.io/apimachinery/pkg/api/errors"
	"k8s.io/apimachinery/pkg/runtime/schema"
	"k8s.io/apimachinery/pkg/util/validation/field"
	ctrl "sigs.k8s.io/controller-runtime"
	"sigs.k8s.io/controller-runtime/pkg/webhook/admission"
)

// The webhook paths controller-gen writes into config/webhook (the markers below).
//
// +kubebuilder:webhook:path=/mutate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisorcluster,mutating=true,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisorclusters,verbs=create;update,versions=v1alpha1,name=default.orbivisorcluster.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/validate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisorcluster,mutating=false,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisorclusters,verbs=create;update,versions=v1alpha1,name=validation.orbivisorcluster.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/mutate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisormachine,mutating=true,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachines,verbs=create;update,versions=v1alpha1,name=default.orbivisormachine.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/validate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisormachine,mutating=false,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachines,verbs=create;update,versions=v1alpha1,name=validation.orbivisormachine.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/mutate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisormachinetemplate,mutating=true,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachinetemplates,verbs=create;update,versions=v1alpha1,name=default.orbivisormachinetemplate.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/validate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisormachinetemplate,mutating=false,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisormachinetemplates,verbs=create;update,versions=v1alpha1,name=validation.orbivisormachinetemplate.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/mutate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisorclustertemplate,mutating=true,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisorclustertemplates,verbs=create;update,versions=v1alpha1,name=default.orbivisorclustertemplate.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1
// +kubebuilder:webhook:path=/validate-infrastructure-cluster-x-k8s-io-v1alpha1-orbivisorclustertemplate,mutating=false,failurePolicy=fail,sideEffects=None,groups=infrastructure.cluster.x-k8s.io,resources=orbivisorclustertemplates,verbs=create;update,versions=v1alpha1,name=validation.orbivisorclustertemplate.infrastructure.cluster.x-k8s.io,admissionReviewVersions=v1

// SetupWebhooks registers the defaulting and validating webhooks of the four kinds.
func SetupWebhooks(mgr ctrl.Manager) error {
	if err := ctrl.NewWebhookManagedBy(mgr, &OrbivisorCluster{}).
		WithDefaulter(ClusterWebhook{}).WithValidator(ClusterWebhook{}).Complete(); err != nil {
		return err
	}
	if err := ctrl.NewWebhookManagedBy(mgr, &OrbivisorMachine{}).
		WithDefaulter(MachineWebhook{}).WithValidator(MachineWebhook{}).Complete(); err != nil {
		return err
	}
	if err := ctrl.NewWebhookManagedBy(mgr, &OrbivisorMachineTemplate{}).
		WithDefaulter(MachineTemplateWebhook{}).WithValidator(MachineTemplateWebhook{}).Complete(); err != nil {
		return err
	}
	return ctrl.NewWebhookManagedBy(mgr, &OrbivisorClusterTemplate{}).
		WithDefaulter(ClusterTemplateWebhook{}).WithValidator(ClusterTemplateWebhook{}).Complete()
}

func invalid(kind, name string, errs field.ErrorList) error {
	if len(errs) == 0 {
		return nil
	}
	return apierrors.NewInvalid(schema.GroupKind{Group: GroupVersion.Group, Kind: kind}, name, errs)
}

var specPath = field.NewPath("spec")
var templatePath = field.NewPath("spec", "template", "spec")

// ClusterWebhook defaults and validates OrbivisorClusters.
type ClusterWebhook struct{}

var (
	_ admission.Defaulter[*OrbivisorCluster] = ClusterWebhook{}
	_ admission.Validator[*OrbivisorCluster] = ClusterWebhook{}
)

// Default fills the defaults.
func (ClusterWebhook) Default(_ context.Context, c *OrbivisorCluster) error {
	c.Spec.Default()
	return nil
}

// ValidateCreate checks a new cluster.
func (ClusterWebhook) ValidateCreate(_ context.Context, c *OrbivisorCluster) (admission.Warnings, error) {
	return nil, invalid("OrbivisorCluster", c.Name, c.Spec.Validate(specPath))
}

// ValidateUpdate checks a change.
func (ClusterWebhook) ValidateUpdate(_ context.Context, old, c *OrbivisorCluster) (admission.Warnings, error) {
	return nil, invalid("OrbivisorCluster", c.Name, c.Spec.ValidateUpdate(&old.Spec, specPath))
}

// ValidateDelete allows deletes.
func (ClusterWebhook) ValidateDelete(context.Context, *OrbivisorCluster) (admission.Warnings, error) {
	return nil, nil
}

// MachineWebhook defaults and validates OrbivisorMachines.
type MachineWebhook struct{}

var (
	_ admission.Defaulter[*OrbivisorMachine] = MachineWebhook{}
	_ admission.Validator[*OrbivisorMachine] = MachineWebhook{}
)

// Default fills the defaults.
func (MachineWebhook) Default(_ context.Context, m *OrbivisorMachine) error {
	m.Spec.Default()
	return nil
}

// ValidateCreate checks a new machine.
func (MachineWebhook) ValidateCreate(_ context.Context, m *OrbivisorMachine) (admission.Warnings, error) {
	return nil, invalid("OrbivisorMachine", m.Name, m.Spec.Validate(specPath))
}

// ValidateUpdate checks a change.
func (MachineWebhook) ValidateUpdate(_ context.Context, old, m *OrbivisorMachine) (admission.Warnings, error) {
	return nil, invalid("OrbivisorMachine", m.Name, m.Spec.ValidateUpdate(&old.Spec, specPath))
}

// ValidateDelete allows deletes.
func (MachineWebhook) ValidateDelete(context.Context, *OrbivisorMachine) (admission.Warnings, error) {
	return nil, nil
}

// MachineTemplateWebhook defaults and validates OrbivisorMachineTemplates.
type MachineTemplateWebhook struct{}

var (
	_ admission.Defaulter[*OrbivisorMachineTemplate] = MachineTemplateWebhook{}
	_ admission.Validator[*OrbivisorMachineTemplate] = MachineTemplateWebhook{}
)

// Default fills the defaults of the machine spec.
func (MachineTemplateWebhook) Default(_ context.Context, t *OrbivisorMachineTemplate) error {
	t.Spec.Template.Spec.Default()
	return nil
}

// ValidateCreate checks a new template.
func (MachineTemplateWebhook) ValidateCreate(_ context.Context, t *OrbivisorMachineTemplate) (admission.Warnings, error) {
	errs := t.Spec.Template.Spec.Validate(templatePath)
	if t.Spec.Template.Spec.ProviderID != "" {
		errs = append(errs, field.Forbidden(templatePath.Child("providerID"), "is set by the provider"))
	}
	return nil, invalid("OrbivisorMachineTemplate", t.Name, errs)
}

// ValidateUpdate keeps the template as it is (Cluster API rolls machines to a new template).
func (MachineTemplateWebhook) ValidateUpdate(_ context.Context, old, t *OrbivisorMachineTemplate) (admission.Warnings, error) {
	errs := t.Spec.Template.Spec.ValidateUpdate(&old.Spec.Template.Spec, templatePath)
	return nil, invalid("OrbivisorMachineTemplate", t.Name, errs)
}

// ValidateDelete allows deletes.
func (MachineTemplateWebhook) ValidateDelete(context.Context, *OrbivisorMachineTemplate) (admission.Warnings, error) {
	return nil, nil
}

// ClusterTemplateWebhook defaults and validates OrbivisorClusterTemplates.
type ClusterTemplateWebhook struct{}

var (
	_ admission.Defaulter[*OrbivisorClusterTemplate] = ClusterTemplateWebhook{}
	_ admission.Validator[*OrbivisorClusterTemplate] = ClusterTemplateWebhook{}
)

// Default fills the defaults of the cluster spec.
func (ClusterTemplateWebhook) Default(_ context.Context, t *OrbivisorClusterTemplate) error {
	t.Spec.Template.Spec.Default()
	return nil
}

// ValidateCreate checks a new template.
func (ClusterTemplateWebhook) ValidateCreate(_ context.Context, t *OrbivisorClusterTemplate) (admission.Warnings, error) {
	return nil, invalid("OrbivisorClusterTemplate", t.Name, t.Spec.Template.Spec.Validate(templatePath))
}

// ValidateUpdate checks a change like a cluster's.
func (ClusterTemplateWebhook) ValidateUpdate(_ context.Context, old, t *OrbivisorClusterTemplate) (admission.Warnings, error) {
	errs := t.Spec.Template.Spec.ValidateUpdate(&old.Spec.Template.Spec, templatePath)
	return nil, invalid("OrbivisorClusterTemplate", t.Name, errs)
}

// ValidateDelete allows deletes.
func (ClusterTemplateWebhook) ValidateDelete(context.Context, *OrbivisorClusterTemplate) (admission.Warnings, error) {
	return nil, nil
}
