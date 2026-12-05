package v1alpha1

import (
	metav1 "k8s.io/apimachinery/pkg/apis/meta/v1"
	clusterv1 "sigs.k8s.io/cluster-api/api/core/v1beta2"
)

// ClusterFinalizer lets the provider delete the endpoint load balancer before the OrbivisorCluster goes.
const ClusterFinalizer = "orbivisorcluster.infrastructure.cluster.x-k8s.io"

// DefaultCredentialsSecret is the Secret `orbivisorctl k8s credentials` writes for the provider.
const DefaultCredentialsSecret = "orbivisor-capi-credentials"

// DefaultAPIServerPort is the API server port of the control plane endpoint.
const DefaultAPIServerPort = 6443

// Condition types and reasons (Cluster API v1beta2 conditions: metav1.Condition).
const (
	// ReadyCondition mirrors into the Cluster's InfrastructureReady (OrbivisorCluster) and the
	// Machine's InfrastructureReady (OrbivisorMachine).
	ReadyCondition = "Ready"
	// LoadBalancerReadyCondition is the endpoint load balancer (endpoint.loadBalancer only).
	LoadBalancerReadyCondition = "LoadBalancerReady"

	// OrbivisorTooOldReason: the Orbivisor cluster lacks a feature the provider needs (an older
	// server or a rolling upgrade); the message names the features.
	OrbivisorTooOldReason = "OrbivisorTooOld"
	// CredentialsErrorReason: the credentials Secret is missing or wrong, or Orbivisor refuses it.
	CredentialsErrorReason = "CredentialsError"
	// FolderErrorReason: the VM folder is missing and cannot be made.
	FolderErrorReason = "FolderError"
	// LoadBalancerErrorReason: the endpoint load balancer cannot be made.
	LoadBalancerErrorReason = "LoadBalancerError"
	// NameConflictReason: an Orbivisor object of the provider's name belongs to someone else.
	NameConflictReason = "NameConflict"
	// OrbivisorErrorReason: another Orbivisor API error (retried).
	OrbivisorErrorReason = "OrbivisorError"
	// ProvisionedReason: done.
	ProvisionedReason = "Provisioned"
	// DeletingReason: deletion is in progress.
	DeletingReason = "Deleting"
	// WaitingForMachinesReason: the cluster waits for its machines to be deleted.
	WaitingForMachinesReason = "WaitingForMachines"
)

// OrbivisorClusterSpec is the Orbivisor side of a workload cluster.
type OrbivisorClusterSpec struct {
	// controlPlaneEndpoint is the API server endpoint. Left empty, the provider fills it from the
	// endpoint load balancer's VIP (or the kube-vip address).
	// +optional
	ControlPlaneEndpoint clusterv1.APIEndpoint `json:"controlPlaneEndpoint,omitempty,omitzero"`

	// endpoint says how the control plane endpoint is served: an Orbivisor load balancer on an SDN
	// network, or kube-vip (a static pod the template adds — for bridged networks).
	// +required
	Endpoint EndpointSpec `json:"endpoint"`

	// folder is the VM folder path of the cluster's machines. Default: /k8s/<cluster>, where <cluster>
	// is the `cluster` of the credentials (the fence label value).
	// +optional
	// +kubebuilder:validation:MaxLength=512
	Folder string `json:"folder,omitempty"`

	// credentialsRef is the Secret (in this namespace) whose config.yaml holds the Orbivisor URL, token,
	// CA fingerprint and cluster (`orbivisorctl k8s credentials`). Default: orbivisor-capi-credentials.
	// +optional
	CredentialsRef *SecretReference `json:"credentialsRef,omitempty"`

	// placement says how machines are spread.
	// +optional
	Placement *PlacementSpec `json:"placement,omitempty"`
}

// EndpointSpec is one of loadBalancer and kubeVip.
type EndpointSpec struct {
	// loadBalancer serves the endpoint with the Orbivisor load balancer k8s-<cluster>-apiserver.
	// +optional
	LoadBalancer *LoadBalancerEndpoint `json:"loadBalancer,omitempty"`
	// kubeVip serves the endpoint with kube-vip on the control plane machines.
	// +optional
	KubeVip *KubeVipEndpoint `json:"kubeVip,omitempty"`
}

// LoadBalancerEndpoint is an Orbivisor load balancer in front of the control plane machines.
type LoadBalancerEndpoint struct {
	// network is the VIP network (an SDN network with an IPv4 subnet behind a router). The control plane
	// machines' NIC on this network (or their first NIC) are the members.
	// +required
	// +kubebuilder:validation:MinLength=1
	// +kubebuilder:validation:MaxLength=63
	Network string `json:"network"`
	// externalNetwork gives the load balancer an external VIP on that provider network (the router's
	// external network); the endpoint is then the external VIP.
	// +optional
	// +kubebuilder:validation:MaxLength=63
	ExternalNetwork string `json:"externalNetwork,omitempty"`
	// folder is the network folder the load balancer goes to: a path ("/k8s", "workspace:/team/k8s") or
	// a folder id — the --lb-network of `orbivisorctl k8s credentials`, where the credentials may make
	// load balancers. Empty: the root of the network tree (the token then needs network.config there).
	// +optional
	// +kubebuilder:validation:MaxLength=255
	Folder string `json:"folder,omitempty"`
	// port is the listener and API server port. Default 6443.
	// +optional
	// +kubebuilder:validation:Minimum=1
	// +kubebuilder:validation:Maximum=65535
	Port int32 `json:"port,omitempty"`
}

// KubeVipEndpoint is a virtual IP kube-vip holds on the control plane machines.
type KubeVipEndpoint struct {
	// address is the virtual IP.
	// +required
	// +kubebuilder:validation:MinLength=1
	Address string `json:"address"`
	// port is the API server port. Default 6443.
	// +optional
	// +kubebuilder:validation:Minimum=1
	// +kubebuilder:validation:Maximum=65535
	Port int32 `json:"port,omitempty"`
}

// SecretReference names a Secret in the object's namespace.
type SecretReference struct {
	// name of the Secret.
	// +required
	// +kubebuilder:validation:MinLength=1
	// +kubebuilder:validation:MaxLength=253
	Name string `json:"name"`
}

// PlacementSpec is how machines are placed on Orbivisor nodes.
type PlacementSpec struct {
	// spreadControlPlane places each control plane machine on the node of its failure domain (zone)
	// that runs the fewest control plane machines of the cluster. Default true.
	// +optional
	SpreadControlPlane *bool `json:"spreadControlPlane,omitempty"`
}

// OrbivisorClusterStatus is what the provider observed.
type OrbivisorClusterStatus struct {
	// initialization is the Cluster API contract's provisioning flag.
	// +optional
	Initialization ClusterInitializationStatus `json:"initialization,omitempty,omitzero"`

	// failureDomains are the zones of the Orbivisor nodes (the node label `zone`, or one per node
	// without zones).
	// +optional
	// +listType=map
	// +listMapKey=name
	// +kubebuilder:validation:MaxItems=100
	FailureDomains []clusterv1.FailureDomain `json:"failureDomains,omitempty"`

	// conditions: Ready, LoadBalancerReady.
	// +optional
	// +listType=map
	// +listMapKey=type
	// +kubebuilder:validation:MaxItems=32
	Conditions []metav1.Condition `json:"conditions,omitempty"`

	// region is the Orbivisor cluster name.
	// +optional
	Region string `json:"region,omitempty"`

	// clusterLabel is the value of the label k8s.orbivisor.io/cluster on the cluster's Orbivisor
	// objects (the credentials' cluster).
	// +optional
	ClusterLabel string `json:"clusterLabel,omitempty"`

	// folderID is the id of the VM folder.
	// +optional
	FolderID string `json:"folderID,omitempty"`

	// folderCreated is set when the provider made the folder (it deletes only such a folder, when empty;
	// the folder of `orbivisorctl k8s credentials` carries the components' grants and stays).
	// +optional
	FolderCreated bool `json:"folderCreated,omitempty"`

	// loadBalancer is the endpoint load balancer.
	// +optional
	LoadBalancer *LoadBalancerStatus `json:"loadBalancer,omitempty"`
}

// ClusterInitializationStatus is the Cluster API contract's initialization status.
// +kubebuilder:validation:MinProperties=1
type ClusterInitializationStatus struct {
	// provisioned is true once the cluster infrastructure (folder, endpoint) is ready.
	// +optional
	Provisioned *bool `json:"provisioned,omitempty"`
}

// LoadBalancerStatus is the endpoint load balancer.
type LoadBalancerStatus struct {
	// id of the Orbivisor load balancer.
	ID string `json:"id,omitempty"`
	// name of the Orbivisor load balancer.
	Name string `json:"name,omitempty"`
	// vip is the internal VIP.
	VIP string `json:"vip,omitempty"`
	// externalIP is the external VIP when there is one.
	ExternalIP string `json:"externalIP,omitempty"`
}

// +kubebuilder:object:root=true
// +kubebuilder:resource:path=orbivisorclusters,scope=Namespaced,categories=cluster-api,shortName=ovc
// +kubebuilder:storageversion
// +kubebuilder:subresource:status
// +kubebuilder:printcolumn:name="Cluster",type="string",JSONPath=".metadata.labels['cluster\\.x-k8s\\.io/cluster-name']"
// +kubebuilder:printcolumn:name="Provisioned",type="boolean",JSONPath=".status.initialization.provisioned"
// +kubebuilder:printcolumn:name="Endpoint",type="string",JSONPath=".spec.controlPlaneEndpoint.host"
// +kubebuilder:printcolumn:name="Age",type="date",JSONPath=".metadata.creationTimestamp"

// OrbivisorCluster is the infrastructure of a Cluster API cluster on Orbivisor.
type OrbivisorCluster struct {
	metav1.TypeMeta   `json:",inline"`
	metav1.ObjectMeta `json:"metadata,omitempty"`

	Spec   OrbivisorClusterSpec   `json:"spec,omitempty"`
	Status OrbivisorClusterStatus `json:"status,omitempty"`
}

// +kubebuilder:object:root=true

// OrbivisorClusterList is a list of OrbivisorCluster.
type OrbivisorClusterList struct {
	metav1.TypeMeta `json:",inline"`
	metav1.ListMeta `json:"metadata,omitempty"`
	Items           []OrbivisorCluster `json:"items"`
}

// GetConditions returns the conditions (Cluster API util/conditions).
func (c *OrbivisorCluster) GetConditions() []metav1.Condition { return c.Status.Conditions }

// SetConditions sets the conditions.
func (c *OrbivisorCluster) SetConditions(conditions []metav1.Condition) {
	c.Status.Conditions = conditions
}

func init() {
	objectTypes = append(objectTypes, &OrbivisorCluster{}, &OrbivisorClusterList{})
}
