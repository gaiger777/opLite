//go:build e2e

package e2e

import "fmt"

const namespaceYAML = `apiVersion: v1
kind: Namespace
metadata:
  name: ` + ns + `
---
`

// pvcYAML is a PVC of the chart's example StorageClass (orbivisor); snapshot names a VolumeSnapshot to
// restore from.
func pvcYAML(name, size, mode, snapshot string) string {
	source := ""
	if snapshot != "" {
		source = fmt.Sprintf(`  dataSource:
    apiGroup: snapshot.storage.k8s.io
    kind: VolumeSnapshot
    name: %s
`, snapshot)
	}
	return fmt.Sprintf(`apiVersion: v1
kind: PersistentVolumeClaim
metadata:
  name: %s
  namespace: %s
spec:
  storageClassName: orbivisor
  accessModes: [ReadWriteOnce]
  volumeMode: %s
  resources:
    requests:
      storage: %s
%s---
`, name, ns, mode, size, source)
}

// podYAML mounts the PVC at /data, runs script and sleeps; notOn keeps it off that node.
func podYAML(name, pvc, notOn, script string) string {
	affinity := ""
	if notOn != "" {
		affinity = fmt.Sprintf(`  affinity:
    nodeAffinity:
      requiredDuringSchedulingIgnoredDuringExecution:
        nodeSelectorTerms:
          - matchExpressions:
              - key: kubernetes.io/hostname
                operator: NotIn
                values: [%s]
`, notOn)
	}
	return fmt.Sprintf(`apiVersion: v1
kind: Pod
metadata:
  name: %s
  namespace: %s
spec:
%s  terminationGracePeriodSeconds: 1
  containers:
    - name: c
      image: busybox:1.37
      command: [sh, -c, '%s && sleep 86400']
      volumeMounts:
        - name: data
          mountPath: /data
  volumes:
    - name: data
      persistentVolumeClaim:
        claimName: %s
---
`, name, ns, affinity, script, pvc)
}

func blockPodYAML(name, pvc string) string {
	return fmt.Sprintf(`apiVersion: v1
kind: Pod
metadata:
  name: %s
  namespace: %s
spec:
  terminationGracePeriodSeconds: 1
  containers:
    - name: c
      image: busybox:1.37
      command: [sleep, "86400"]
      volumeDevices:
        - name: data
          devicePath: /dev/xvda
  volumes:
    - name: data
      persistentVolumeClaim:
        claimName: %s
`, name, ns, pvc)
}

func snapshotYAML(name, pvc string) string {
	return fmt.Sprintf(`apiVersion: snapshot.storage.k8s.io/v1
kind: VolumeSnapshot
metadata:
  name: %s
  namespace: %s
spec:
  volumeSnapshotClassName: orbivisor
  source:
    persistentVolumeClaimName: %s
`, name, ns, pvc)
}

const nginxYAML = `apiVersion: apps/v1
kind: Deployment
metadata:
  name: web
  namespace: ` + ns + `
spec:
  replicas: 2
  selector:
    matchLabels: {app: web}
  template:
    metadata:
      labels: {app: web}
    spec:
      containers:
        - name: nginx
          image: nginx:1.29-alpine
          ports:
            - containerPort: 80
---
apiVersion: v1
kind: Service
metadata:
  name: web
  namespace: ` + ns + `
spec:
  type: LoadBalancer
  selector: {app: web}
  ports:
    - port: 80
      targetPort: 80
`
