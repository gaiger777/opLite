package v1alpha1

import (
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
)

// OrbivisorMachineTemplateSpec is the machine every Machine of a MachineDeployment or control plane gets.
type OrbivisorMachineTemplateSpec struct {
	// template is the machine.
	// +required
	Template OrbivisorMachineTemplateResource `json:"template"`
}

// OrbivisorMachineTemplateResource is the metadata and spec of the machines.
type OrbivisorMachineTemplateResource struct {
	// metadata of the machines.
	// +optional
	ObjectMeta clusterv1.ObjectMeta `json:"metadata,omitempty,omitzero"`
	// spec of the machines.
	// +required
	Spec OrbivisorMachineSpec `json:"spec"`
}

// +kubebuilder:object:root=true
// +kubebuilder:resource:path=orbivisormachinetemplates,scope=Namespaced,categories=cluster-api,shortName=ovmt
// +kubebuilder:storageversion

// OrbivisorMachineTemplate is the template of OrbivisorMachines.
type OrbivisorMachineTemplate struct {
	metav1.TypeMeta   `json:",inline"`
	metav1.ObjectMeta `json:"metadata,omitempty"`

	Spec OrbivisorMachineTemplateSpec `json:"spec,omitempty"`
}

// +kubebuilder:object:root=true

// OrbivisorMachineTemplateList is a list of OrbivisorMachineTemplate.
type OrbivisorMachineTemplateList struct {
	metav1.TypeMeta `json:",inline"`
	metav1.ListMeta `json:"metadata,omitempty"`
	Items           []OrbivisorMachineTemplate `json:"items"`
}

// OrbivisorClusterTemplateSpec is the cluster a ClusterClass makes.
type OrbivisorClusterTemplateSpec struct {
	// template is the cluster.
	// +required
	Template OrbivisorClusterTemplateResource `json:"template"`
}

// OrbivisorClusterTemplateResource is the metadata and spec of the cluster.
type OrbivisorClusterTemplateResource struct {
	// metadata of the cluster.
	// +optional
	ObjectMeta clusterv1.ObjectMeta `json:"metadata,omitempty,omitzero"`
	// spec of the cluster.
	// +required
	Spec OrbivisorClusterSpec `json:"spec"`
}

// +kubebuilder:object:root=true
// +kubebuilder:resource:path=orbivisorclustertemplates,scope=Namespaced,categories=cluster-api,shortName=ovct
// +kubebuilder:storageversion

// OrbivisorClusterTemplate is the template of OrbivisorClusters (ClusterClass).
type OrbivisorClusterTemplate struct {
	metav1.TypeMeta   `json:",inline"`
	metav1.ObjectMeta `json:"metadata,omitempty"`

	Spec OrbivisorClusterTemplateSpec `json:"spec,omitempty"`
}

// +kubebuilder:object:root=true

// OrbivisorClusterTemplateList is a list of OrbivisorClusterTemplate.
type OrbivisorClusterTemplateList struct {
	metav1.TypeMeta `json:",inline"`
	metav1.ListMeta `json:"metadata,omitempty"`
	Items           []OrbivisorClusterTemplate `json:"items"`
}

func init() {
	objectTypes = append(objectTypes, &OrbivisorMachineTemplate{}, &OrbivisorMachineTemplateList{},
		&OrbivisorClusterTemplate{}, &OrbivisorClusterTemplateList{})
}
