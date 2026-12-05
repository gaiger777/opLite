// Package e2e is the Kubernetes integration's end-to-end test (plan 88-11, design §15.1): a management
// cluster (kind, or one given by E2E_MGMT_KUBECONFIG) runs Cluster API with infrastructure-orbivisor,
// clusterctl makes a workload cluster from cluster-template-lab.yaml on a real Orbivisor cluster, the
// CSI driver and the cloud controller manager are installed into it, and the test drives PVCs, volume
// snapshots, a block volume, a re-attach on another node, a LoadBalancer Service, a MachineDeployment
// scale 1 → 2 → 1, the label fence and the cluster's deletion — then nothing labelled is left.
//
// It runs where the management cluster can reach the workload cluster's API server VIP and this test
// can reach the Service's VIP (the lab: svc01; CI: the k8s-kvm probe job). Tools on PATH: kubectl,
// clusterctl, helm, orbivisorctl (logged in as an administrator — `k8s credentials create`) and kind
// unless E2E_MGMT_KUBECONFIG is set. See docs/guide/kubernetes.md "e2e" for the variables.
//
//	go test -tags e2e -timeout 3h -v ./test/e2e
package e2e
