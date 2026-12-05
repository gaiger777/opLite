package v1alpha1

import (
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
	ipamv1 "sigs.k8s.io/cluster-api/api/ipam/v1beta2"
)

// MachineFinalizer lets the provider delete the VM before the OrbivisorMachine goes.
const MachineFinalizer = "orbivisormachine.infrastructure.cluster.x-k8s.io"

// Machine condition types and reasons (besides Ready and the shared reasons above).
const (
	// VMProvisionedCondition: the VM exists (cloned, or adopted by name).
	VMProvisionedCondition = "VMProvisioned"
	// VMReadyCondition: the VM runs and the machine has its provider ID and addresses.
	VMReadyCondition = "VMReady"

	// WaitingForClusterInfrastructureReason: the OrbivisorCluster is not provisioned yet.
	WaitingForClusterInfrastructureReason = "WaitingForClusterInfrastructure"
	// WaitingForBootstrapDataReason: the Machine has no bootstrap data secret yet.
	WaitingForBootstrapDataReason = "WaitingForBootstrapData"
	// WaitingForIPAddressReason: an IPAddressClaim has no address yet.
	WaitingForIPAddressReason = "WaitingForIPAddress"
	// CloningReason: the clone Task runs.
	CloningReason = "Cloning"
	// CloneFailedReason: the clone Task failed (retried).
	CloneFailedReason = "CloneFailed"
	// PoweringOnReason: the VM is starting.
	PoweringOnReason = "PoweringOn"
	// VMRunningReason: the VM runs.
	VMRunningReason = "VMRunning"
)

// OrbivisorMachineSpec is the VM of one Machine: a clone of a template VM.
type OrbivisorMachineSpec struct {
	// providerID is orbivisor://<vm-id> (set by the provider).
	// +optional
	// +kubebuilder:validation:MinLength=1
	// +kubebuilder:validation:MaxLength=512
	ProviderID string `json:"providerID,omitempty"`

	// template is the template VM (name or id) the machine is cloned from (a node image: cloud-init,
	// guest agent, kubeadm).
	// +required
	// +kubebuilder:validation:MinLength=1
	// +kubebuilder:validation:MaxLength=63
	Template string `json:"template"`

	// linkedClone makes the disks linked clones of the template's (same pool, a backend that can).
	// false copies them whole. Default true.
	// +optional
	LinkedClone *bool `json:"linkedClone,omitempty"`

	// pool is the storage pool of the new disks. Default: the template's pool.
	// +optional
	// +kubebuilder:validation:MaxLength=63
	Pool string `json:"pool,omitempty"`

	// vcpus overrides the template's vCPU count.
	// +optional
	// +kubebuilder:validation:Minimum=1
	// +kubebuilder:validation:Maximum=512
	VCPUs int32 `json:"vcpus,omitempty"`

	// memoryMiB overrides the template's memory.
	// +optional
	// +kubebuilder:validation:Minimum=128
	MemoryMiB int32 `json:"memoryMiB,omitempty"`

	// diskSizeGiB grows the first (root) disk to this size.
	// +optional
	// +kubebuilder:validation:Minimum=1
	DiskSizeGiB int32 `json:"diskSizeGiB,omitempty"`

	// network sets the NICs' networks and addresses.
	// +optional
	Network *NetworkSpec `json:"network,omitempty"`

	// scsiController gives the VM a virtio-scsi controller (the CSI driver attaches volumes as SCSI
	// LUNs, 32 per node, without PCIe ports). Default true.
	// +optional
	ScsiController *bool `json:"scsiController,omitempty"`
}

// NetworkSpec is the NICs of the machine, in the template's NIC order.
type NetworkSpec struct {
	// devices are the NICs: device i is the template's NIC i.
	// +optional
	// +listType=atomic
	// +kubebuilder:validation:MaxItems=16
	Devices []NetworkDevice `json:"devices,omitempty"`
}

// NetworkDevice is one NIC.
type NetworkDevice struct {
	// network is the Orbivisor network of the NIC. Empty keeps the template's.
	// +optional
	// +kubebuilder:validation:MaxLength=63
	Network string `json:"network,omitempty"`
	// ipPoolRef takes the NIC's static address from a Cluster API IPAM pool (an IPAddressClaim — for
	// bridged networks; SDN networks get addresses from Orbivisor). Without it the NIC uses DHCP.
	// +optional
	IPPoolRef *ipamv1.IPPoolReference `json:"ipPoolRef,omitempty"`
}

// OrbivisorMachineStatus is what the provider observed.
type OrbivisorMachineStatus struct {
	// initialization is the Cluster API contract's provisioning flag.
	// +optional
	Initialization MachineInitializationStatus `json:"initialization,omitempty,omitzero"`

	// addresses of the VM (host name, SDN addresses, static addresses, guest agent addresses).
	// +optional
	// +listType=atomic
	// +kubebuilder:validation:MaxItems=32
	Addresses []clusterv1.MachineAddress `json:"addresses,omitempty"`

	// failureDomain is the zone the VM was placed in.
	// +optional
	FailureDomain string `json:"failureDomain,omitempty"`

	// conditions: Ready, VMProvisioned, VMReady.
	// +optional
	// +listType=map
	// +listMapKey=type
	// +kubebuilder:validation:MaxItems=32
	Conditions []metav1.Condition `json:"conditions,omitempty"`

	// vmID is the Orbivisor VM id.
	// +optional
	VMID string `json:"vmID,omitempty"`

	// node is the Orbivisor node the VM runs on.
	// +optional
	Node string `json:"node,omitempty"`

	// task is the clone Task the provider waits for.
	// +optional
	Task string `json:"task,omitempty"`

	// volumes are the VM's own disk volumes (made by the clone), deleted with the VM. Volumes the CSI
	// driver attached later are not here and stay.
	// +optional
	// +listType=atomic
	Volumes []string `json:"volumes,omitempty"`
}

// MachineInitializationStatus is the Cluster API contract's initialization status.
// +kubebuilder:validation:MinProperties=1
type MachineInitializationStatus struct {
	// provisioned is true once the VM runs with its provider ID.
	// +optional
	Provisioned *bool `json:"provisioned,omitempty"`
}

// +kubebuilder:object:root=true
// +kubebuilder:resource:path=orbivisormachines,scope=Namespaced,categories=cluster-api,shortName=ovm
// +kubebuilder:storageversion
// +kubebuilder:subresource:status
// +kubebuilder:printcolumn:name="Cluster",type="string",JSONPath=".metadata.labels['cluster\\.x-k8s\\.io/cluster-name']"
// +kubebuilder:printcolumn:name="Provisioned",type="boolean",JSONPath=".status.initialization.provisioned"
// +kubebuilder:printcolumn:name="ProviderID",type="string",JSONPath=".spec.providerID"
// +kubebuilder:printcolumn:name="Node",type="string",JSONPath=".status.node"
// +kubebuilder:printcolumn:name="Age",type="date",JSONPath=".metadata.creationTimestamp"

// OrbivisorMachine is the Orbivisor VM of a Cluster API Machine.
type OrbivisorMachine struct {
	metav1.TypeMeta   `json:",inline"`
	metav1.ObjectMeta `json:"metadata,omitempty"`

	Spec   OrbivisorMachineSpec   `json:"spec,omitempty"`
	Status OrbivisorMachineStatus `json:"status,omitempty"`
}

// +kubebuilder:object:root=true

// OrbivisorMachineList is a list of OrbivisorMachine.
type OrbivisorMachineList struct {
	metav1.TypeMeta `json:",inline"`
	metav1.ListMeta `json:"metadata,omitempty"`
	Items           []OrbivisorMachine `json:"items"`
}

// GetConditions returns the conditions (Cluster API util/conditions).
func (m *OrbivisorMachine) GetConditions() []metav1.Condition { return m.Status.Conditions }

// SetConditions sets the conditions.
func (m *OrbivisorMachine) SetConditions(conditions []metav1.Condition) {
	m.Status.Conditions = conditions
}

func init() {
	objectTypes = append(objectTypes, &OrbivisorMachine{}, &OrbivisorMachineList{})
}
