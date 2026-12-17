package resources

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"strings"
)

// FieldType is how a manifest spec field shows in Terraform.
type FieldType int

const (
	// String is a string (also enums).
	String FieldType = iota
	// Int is an integer.
	Int
	// Number is a float.
	Number
	// Bool is a boolean.
	Bool
	// StringList is a list of strings.
	StringList
	// StringMap is a map of strings.
	StringMap
	// Dynamic is any HCL value (objects, lists of objects, tagged unions) in the server's JSON shape.
	Dynamic
)

func (t FieldType) String() string {
	return [...]string{"string", "int", "number", "bool", "list_string", "map_string", "dynamic"}[t]
}

// Field is one manifest spec field (the attribute has the same name).
type Field struct {
	Name     string
	Type     FieldType
	Required bool
	// Defaulted: the stored spec requires it but the server fills a default for manifests.
	Defaulted bool
	// Replace: changing it replaces the object (the server cannot change it in place). Kinds that hold
	// data (VMs, volumes, backup stores) never replace on a spec field: the server's plan blocks the
	// change (`immutable`) and says what to do by hand.
	Replace     bool
	Description string
}

// Secret is a write-only attribute (Terraform 1.11+) for a secret inside the spec: the value is sent
// on create and whenever its version attribute changes, and never stored in the state.
type Secret struct {
	// Attribute is the write-only attribute (`*_wo`); Attribute + "_version" triggers sending it.
	Attribute string
	// Path is the spec path (dots) the value goes to.
	Path        string
	Description string
}

// Kind is one Terraform resource over one manifest kind.
type Kind struct {
	// TypeName is the resource name after "orbivisor_".
	TypeName string
	// Manifest is the manifest kind (Vm, Volume…).
	Manifest    string
	Description string
	// Folder: the object lives in a folder tree (metadata.folder is a path).
	Folder bool
	// State: the VM power state (`state`).
	State bool
	// NoName: metadata.name is not the key (grants — the content is); the name is computed.
	NoName  bool
	Fields  []Field
	Secrets []Secret
	// Excluded spec fields of the OpenAPI schema the resource does not show, with the reason (the
	// schema match test reads it).
	Excluded map[string]string
}

// Key is the manifest key of a document: the name, folders "tree:/parent/name", grants the content.
func (k *Kind) Key(name, folder string, spec map[string]any) string {
	switch k.Manifest {
	case "Folder":
		tree, _ := spec["kind"].(string)
		return tree + ":" + joinPath(folder, name)
	case "Grant":
		return grantKey(spec)
	}
	return name
}

func joinPath(parent, name string) string {
	if parent == "" || parent == "/" {
		return "/" + name
	}
	return strings.TrimRight(parent, "/") + "/" + name
}

// grantKey is the server's grant key: "user:alice operator vm:/prod" (+ " no-propagate").
func grantKey(spec map[string]any) string {
	who := ""
	if u, ok := spec["user"].(string); ok && u != "" {
		who = "user:" + u
	} else if g, ok := spec["group"].(string); ok {
		who = "group:" + g
	}
	role, _ := spec["role"].(string)
	target, _ := spec["target"].(string)
	target = strings.TrimSpace(target)
	if target != "/" {
		if tree, path, ok := strings.Cut(target, ":"); ok && (tree == "vm" || tree == "network" || tree == "storage" || tree == "workspace") {
			target = tree + ":" + strings.TrimRight(path, "/")
		}
	}
	key := fmt.Sprintf("%s %s %s", who, role, target)
	if p, ok := spec["propagate"].(bool); ok && !p {
		key += " no-propagate"
	}
	return key
}

// grantName is the server's export name of a grant ("grant-" + 12 hex digits of the key's SHA-256).
func grantName(key string) string {
	sum := sha256.Sum256([]byte(key))
	return "grant-" + hex.EncodeToString(sum[:])[:12]
}

var folderExcluded = map[string]string{"folder": "metadata.folder (a path)"}

// Kinds are the twenty resources (§10.2; alert rules and HA checks — plan 82; node groups and GPU pools — plan 94).
var Kinds = []*Kind{
	{
		TypeName:    "folder",
		Manifest:    "Folder",
		Description: "A folder in the VM, network or storage tree, or a workspace holding all three kinds (permissions and quotas follow it). `folder` is the parent path.",
		Folder:      true,
		Fields: []Field{
			{Name: "kind", Type: String, Required: true, Replace: true, Description: "Tree: `vm`, `network`, `storage` or `workspace`. Changing it replaces the folder, which fails while the folder holds anything; to turn a folder into a workspace in place run `orbivisorctl folder convert`, then `terraform state rm` the old address and import the new key (`workspace:/path`)."},
			{Name: "quota", Type: Dynamic, Description: "Quota for the folder and everything under it, e.g. `{ vcpus = 16, memory_mib = 65536 }`."},
		},
		Excluded: map[string]string{"name": "metadata.name", "parent": "metadata.folder (parent path)"},
	},
	{
		TypeName:    "network",
		Manifest:    "Network",
		Description: "A network: a Linux bridge/VLAN/VXLAN network or an SDN (OVN) network with subnets.",
		Folder:      true,
		Fields: []Field{
			{Name: "bridge", Type: String, Description: "Host bridge (simple networks)."},
			{Name: "vlan", Type: Int, Replace: true, Description: "VLAN id on the bridge."},
			{Name: "vxlan", Type: Dynamic, Description: "VXLAN overlay settings."},
			{Name: "mtu", Type: Int, Description: "MTU."},
			{Name: "subnets", Type: Dynamic, Description: "Subnets (IPAM) as a list of objects, e.g. `[{ cidr = \"10.0.0.0/24\", gateway = \"10.0.0.1\" }]`."},
			{Name: "sdn", Type: Dynamic, Description: "SDN (OVN) settings: subnets, DHCP, QoS, physnet…"},
		},
		Excluded: folderExcluded,
	},
	{
		TypeName:    "network_zone",
		Manifest:    "NetworkZone",
		Description: "A network zone (like a Proxmox SDN zone): where networks are laid out — a Linux bridge on every node (VLANs), kernel VXLAN, the OVN overlay or an OVN physical network. Networks are still declared with their backing fields (`orbivisor_network`); the zone is the network's when the backing matches. One zone per backing; the cluster makes zones for existing networks on its own.",
		Fields: []Field{
			{Name: "backing", Type: Dynamic, Required: true, Replace: true, Description: "Backing: `{ kind = \"bridge\", bridge = \"vmbr0\" }`, `{ kind = \"vxlan\" }`, `{ kind = \"overlay\" }` or `{ kind = \"physnet\", physnet = \"ext\" }`. Changing it replaces the zone, which fails while it has networks."},
			{Name: "description", Type: String},
			{Name: "mtu", Type: Int, Description: "Default MTU of new networks (vxlan and overlay zones, 1280-9000)."},
			{Name: "tags", Type: Dynamic, Description: "Range new networks pick their tag from when none is given: `{ start = 1000, end = 1999 }` (VNIs in a vxlan zone, VLANs in bridge and physnet zones)."},
		},
	},
	{
		TypeName:    "router",
		Manifest:    "Router",
		Description: "An SDN router: interfaces on SDN networks, an external gateway and static routes.",
		Folder:      true,
		Fields: []Field{
			{Name: "description", Type: String},
			{Name: "external", Type: Dynamic, Description: "External gateway (provider network, SNAT)."},
			{Name: "interfaces", Type: Dynamic, Description: "Interfaces: list of `{ network = \"name\", … }`."},
			{Name: "routes", Type: Dynamic, Description: "Static routes."},
		},
		Excluded: folderExcluded,
	},
	{
		TypeName:    "floating_ip",
		Manifest:    "FloatingIp",
		Description: "A floating IP on an external network, optionally pointing at a VM NIC.",
		Folder:      true,
		Fields: []Field{
			{Name: "network", Type: String, Required: true, Replace: true, Description: "External network name."},
			{Name: "address", Type: String, Description: "Address (empty: the server picks one)."},
			{Name: "description", Type: String},
			{Name: "target", Type: Dynamic, Description: "Target, e.g. `{ vm = \"web01\", nic = 0 }`."},
		},
		Excluded: folderExcluded,
	},
	{
		TypeName:    "security_group",
		Manifest:    "SecurityGroup",
		Description: "A security group (firewall rules VM NICs refer to by name). `folder` is a network folder or workspace path (plan 102); empty is shared by every workspace member.",
		Folder:      true,
		Fields: []Field{
			{Name: "description", Type: String},
			{Name: "rules", Type: Dynamic, Description: "Rules as a list of objects (the whole list is compared). A rule's `remote_group` names another group: the addresses of the SDN NICs that use it."},
			{Name: "mode", Type: String, Description: "`enforce` (default) or `audit`: an audit group logs what its drop rules would block and lets it through."},
		},
		Excluded: folderExcluded,
	},
	{
		TypeName:    "load_balancer",
		Manifest:    "LoadBalancer",
		Description: "An SDN load balancer (VIP, listeners and member VMs).",
		Folder:      true,
		Fields: []Field{
			{Name: "network", Type: String, Required: true, Replace: true, Description: "SDN network of the VIP."},
			{Name: "vip", Type: String, Description: "VIP address (empty: the server picks one)."},
			{Name: "listeners", Type: Dynamic, Required: true, Description: "Listeners with their members."},
			{Name: "affinity_secs", Type: Int},
			{Name: "description", Type: String},
			{Name: "external", Type: Dynamic, Description: "External VIP (floating IP)."},
		},
		Excluded: map[string]string{"folder": "metadata.folder (a path)", "monitors": "health monitors are kept outside manifests (server value)"},
	},
	{
		TypeName:    "volume",
		Manifest:    "Volume",
		Description: "A volume (disk or ISO) in a storage pool. Changing the pool or format is not possible in place; size only grows.",
		Fields: []Field{
			{Name: "pool", Type: String, Required: true, Description: "Storage pool name."},
			{Name: "size_bytes", Type: Int, Required: true, Description: "Size in bytes (grows in place; shrinking is refused)."},
			{Name: "format", Type: String, Defaulted: true, Description: "`qcow2` or `raw` (default: the pool's)."},
			{Name: "content", Type: String, Description: "`disk` (default) or `iso`."},
		},
		Excluded: map[string]string{
			"base":       "linked-clone base (server field)",
			"encryption": "disk encryption keys are server-managed (create encrypted with `orbivisorctl volume create --encrypt`)",
			"shared":     "multi-attach disks are turned on with `orbivisorctl volume share` (checks the VMs using the volume)",
		},
	},
	{
		TypeName:    "vm",
		Manifest:    "Vm",
		Description: "A virtual machine. `state` is `running` or `stopped`. Hardware changes on a running VM hot-plug or apply at the next restart (the plan warns).",
		Folder:      true,
		State:       true,
		Fields: []Field{
			{Name: "cpu", Type: Dynamic, Required: true, Description: "CPU, e.g. `{ cores = 2 }` (sockets, threads, model, flags…)."},
			{Name: "memory_mib", Type: Int, Required: true},
			{Name: "max_memory_mib", Type: Int, Description: "Memory hot-plug ceiling."},
			{Name: "machine", Type: String, Required: true, Description: "Machine type (`q35`, `virt`…)."},
			{Name: "firmware", Type: String, Description: "`bios` or `uefi`."},
			{Name: "secure_boot", Type: Bool},
			{Name: "tpm", Type: Bool},
			{Name: "hardened", Type: Bool, Description: "Hardened VM: needs `firmware = \"uefi\"`, `secure_boot`, `tpm` and an encrypted VM, takes no GPUs, runs only on hardened nodes and never shares memory pages (KSM)."},
			{Name: "confidential", Type: String, Description: "Confidential VM: `sev-snp` or `tdx` (guest memory hidden from the host). Needs `machine = \"q35\"`, UEFI and CPU model `host`, and takes no `secure_boot`, `tpm`, GPUs, hugepages or hot-plug ceilings; runs only on nodes that report the technology ready and is never live-migrated."},
			{Name: "template", Type: Bool, Description: "The VM is a template."},
			{Name: "guest_os", Type: String, Description: "Guest OS (`windows`): a Windows on Arm `virt` VM gets devices Windows ARM64 drives without extra drivers."},
			{Name: "scsi_controller", Type: Bool, Description: "Keep a virtio-scsi controller without scsi disks, so scsi disks can be attached while running."},
			{Name: "disks", Type: Dynamic, Description: "Disks: list of `{ volume = \"name\", bus = \"virtio-blk\" }`."},
			{Name: "cdroms", Type: Dynamic, Description: "CD-ROMs: list of objects."},
			{Name: "nics", Type: Dynamic, Description: "NICs: list of `{ network = \"name\", model = \"virtio\", security_groups = [...] }`. The server fills MAC addresses; they are not compared unless declared."},
			{Name: "cloud_init", Type: Dynamic, Description: "cloud-init (user, ssh_keys, …). Give the password with `cloud_init_password_wo`."},
			{Name: "guest_agent", Type: Dynamic},
			{Name: "ha", Type: Dynamic, Description: "HA: `true`/`false` or an object."},
			{Name: "hugepages", Type: String},
			{Name: "numa", Type: Dynamic},
			{Name: "placement", Type: Dynamic, Description: "Placement: `{ pinned = true }` keeps the balancer from moving it; `{ node_group = \"gpu-a100\", mode = \"soft\" }` puts it on the nodes of a node group (`mode` `hard` — the default — or `soft`)."},
			{Name: "gpus", Type: Dynamic, Description: "GPU requests: list of `{ pool = \"a100\", profile = \"A100-3-20C\", count = 2 }` (`profile` for vgpu and mig pools; `device = \"0000:41:00.0\"` pins one device and needs the VM's node; `display = true` makes it the main display). Leave out `count = 1`, `display = false` and `pin = \"hard\"`: they are the defaults and the server does not echo them. A GPU VM pins all its memory and cannot live-migrate."},
			{Name: "gpu_policy", Type: String, Description: "What a drain or DPM does with this GPU VM, which cannot live-migrate: `block` (default), `restart` (shut down and start on another GPU node) or `stop`."},
			{Name: "gpu_guest_metrics", Type: Bool, Description: "Read passthrough GPU metrics through the guest agent (`nvidia-smi` in the guest; default false)."},
			{Name: "replication", Type: Dynamic},
			{Name: "restart", Type: String, Description: "Restart policy."},
			{Name: "snapshot_schedule", Type: Dynamic},
		},
		Secrets: []Secret{
			{Attribute: "cloud_init_password_wo", Path: "cloud_init.password", Description: "cloud-init password (write-only: never stored in the state). Sent on create and when `cloud_init_password_wo_version` changes."},
		},
		Excluded: map[string]string{
			"folder":     "metadata.folder (a path)",
			"power":      "the `state` attribute",
			"node":       "the scheduler picks the node",
			"encryption": "disk encryption keys are server-managed (`orbivisorctl vm encrypt|decrypt`)",
		},
	},
	{
		TypeName:    "placement_rule",
		Manifest:    "PlacementRule",
		Description: "A placement rule (affinity, anti-affinity, node pinning).",
		Fields: []Field{
			{Name: "kind", Type: String, Required: true, Description: "Rule kind."},
			{Name: "vms", Type: StringList, Description: "VM names."},
			{Name: "vm_tag", Type: String},
			{Name: "nodes", Type: StringList, Description: "Node names."},
			{Name: "node_tag", Type: String},
			{Name: "node_group", Type: String, Description: "The members of this node group (VM and node rules; instead of `nodes` or `node_tag`)."},
			{Name: "weight", Type: Int},
			{Name: "enabled", Type: Bool},
			{Name: "ha_may_violate", Type: Bool},
		},
	},
	{
		TypeName:    "node_group",
		Manifest:    "NodeGroup",
		Description: "A node group (a named set of nodes, like an OpenStack host aggregate): nodes by hand, by label and/or every node with GPUs. Placement rules, HA groups, GPU pools and VMs (`placement.node_group`) refer to it by name; `reserve` keeps its nodes for GPU VMs.",
		Fields: []Field{
			{Name: "nodes", Type: StringList, Description: "Node names."},
			{Name: "selector", Type: String, Description: "Nodes with this label, `key=value` (e.g. `gpu=a100`)."},
			{Name: "auto_gpu", Type: Dynamic, Description: "Every node with a GPU: `{}`, or only the nodes with a device of one GPU pool: `{ pool = \"a100\" }`."},
			{Name: "reserve", Type: Dynamic, Description: "Keep the nodes for GPU VMs: `{ \"for\" = \"gpu\", mode = \"soft\", weight = 80 }` (`soft` — the default — is a placement penalty, `hard` keeps other VMs out), or for VMs with a label: `{ \"for\" = { labels = \"team=ml\" } }`."},
			{Name: "description", Type: String},
			{Name: "metadata", Type: StringMap, Description: "Free key/value metadata."},
			{Name: "ha_reserve", Type: Dynamic, Description: "Group N+1 (plan 101): HA failover room kept on the group's own nodes for VMs placed on it hard, e.g. `{ nodes = 1 }`."},
		},
		Excluded: map[string]string{"folder": "the host folder or workspace (move it with `orbivisorctl folder members move`)"},
	},
	{
		TypeName:    "gpu_pool",
		Manifest:    "GpuPool",
		Description: "A GPU pool: GPUs of one kind used one way (`passthrough`, `vgpu` or `mig`). VMs ask for GPUs by pool name and profile, so they can run on any node with a device of the pool. Give `select` or `devices`, not both.",
		Fields: []Field{
			{Name: "mode", Type: String, Required: true, Description: "`passthrough` (a whole device, no profile), `vgpu` (time-sliced NVIDIA vGPU types) or `mig` (MIG-backed vGPU types)."},
			{Name: "select", Type: Dynamic, Description: "Devices by condition: `{ vendor_id = \"10de\", device_ids = [\"20b5\"], model_contains = \"A100\", node_group = \"gpu\", nodes = [\"svc01\"], vf = false }` (`vendor_id` required; `vf` picks SR-IOV VFs in a passthrough pool)."},
			{Name: "devices", Type: Dynamic, Description: "Devices by hand: list of `{ node = \"svc01\", address = \"0000:41:00.0\" }`."},
			{Name: "vgpu_types", Type: StringList, Description: "Allowed vGPU types (vgpu and mig pools, e.g. `[\"L40S-4Q\"]`); empty allows every type the nodes show."},
			{Name: "mig_layout", Type: StringList, Description: "MIG layout of each GPU (mig pools, e.g. `[\"3g.40gb\", \"2g.20gb\", \"2g.20gb\"]`); a node applies it only to a GPU with no VM."},
			{Name: "allowed_folders", Type: StringList, Description: "VM folder paths (e.g. \"/prod\") whose VMs may use the pool (empty: every folder)."},
			{Name: "description", Type: String},
			{Name: "enabled", Type: Bool, Description: "Give devices to new requests (default true; VMs that have them keep them)."},
		},
	},
	{
		TypeName:    "ha_group",
		Manifest:    "HaGroup",
		Description: "An HA group (node priorities for HA VMs).",
		Fields: []Field{
			{Name: "nodes", Type: Dynamic, Required: true, Description: "Nodes: list of `{ node = \"name\", priority = 1 }`; `[]` with `node_group`."},
			{Name: "node_group", Type: String, Description: "The members of this node group instead of `nodes` (all priority 0)."},
			{Name: "restricted", Type: Bool},
			{Name: "nofailback", Type: Bool},
		},
	},
	{
		TypeName:    "backup_job",
		Manifest:    "BackupJob",
		Description: "A scheduled backup job.",
		Fields: []Field{
			{Name: "vms", Type: Dynamic, Required: true, Description: "VM selector."},
			{Name: "schedule", Type: Dynamic, Required: true, Description: "Schedule."},
			{Name: "store", Type: String, Description: "Backup store name."},
			{Name: "pool", Type: String, Description: "Backup pool name."},
			{Name: "keep", Type: Dynamic, Description: "Retention."},
			{Name: "full_every", Type: Int},
			{Name: "enabled", Type: Bool},
			{Name: "copy_to", Type: Dynamic},
			{Name: "replicate", Type: Dynamic},
		},
	},
	{
		TypeName:    "backup_store",
		Manifest:    "BackupStore",
		Description: "A backup store (directory or S3). Give secrets with the write-only attributes.",
		Fields: []Field{
			{Name: "backend", Type: Dynamic, Required: true, Description: "Backend (`{ kind = \"dir\", path = … }` or S3)."},
			{Name: "encryption", Type: Dynamic, Description: "Encryption (the key goes in `encryption_key_wo`)."},
			{Name: "gc", Type: Dynamic},
			{Name: "verify", Type: Dynamic},
			{Name: "max_streams", Type: Int},
			{Name: "read_only", Type: Bool},
			{Name: "immutability", Type: Dynamic, Description: "Backup lock policy, e.g. `{ days = 30 }` (1-3650): nobody (not even an admin) can delete a ready backup of the store for that many days after it was made. It only grows: a smaller value or removing it fails the plan (`lock_policy_decrease`)."},
		},
		Secrets: []Secret{
			{Attribute: "encryption_key_wo", Path: "encryption.key", Description: "Encryption master key (base64; write-only). Only used when the store is created."},
			{Attribute: "s3_secret_access_key_wo", Path: "backend.s3.secret_access_key", Description: "S3 secret access key (write-only). Sent on create and when `s3_secret_access_key_wo_version` changes."},
		},
	},
	{
		TypeName:    "grant",
		Manifest:    "Grant",
		Description: "A permission grant: a user or group gets a role on `/`, a folder (`vm:/prod`) or an object (`vm/web01`). Any change replaces the grant.",
		NoName:      true,
		Fields: []Field{
			{Name: "user", Type: String, Replace: true, Description: "User name (or `group`)."},
			{Name: "group", Type: String, Replace: true, Description: "Group name (or `user`)."},
			{Name: "role", Type: String, Required: true, Replace: true, Description: "Built-in role (admin, operator, viewer) or access role name."},
			{Name: "target", Type: String, Required: true, Replace: true},
			{Name: "propagate", Type: Bool, Replace: true, Description: "Applies below the folder (default true)."},
		},
	},
	{
		TypeName:    "access_role",
		Manifest:    "AccessRole",
		Description: "A custom access role (a set of privileges).",
		Fields: []Field{
			{Name: "privileges", Type: StringList, Required: true},
			{Name: "description", Type: String},
		},
	},
	{
		TypeName:    "certificate",
		Manifest:    "Certificate",
		Description: "An ACME certificate for the API/web listener (the cluster orders and renews it).",
		Fields: []Field{
			{Name: "account", Type: String, Required: true, Description: "ACME account name."},
			{Name: "names", Type: StringList, Required: true, Description: "DNS names (`{node}` expands per node)."},
			{Name: "challenge", Type: Dynamic, Required: true, Description: "`{ kind = \"http01\" }` or `{ kind = \"dns01\", dns = \"provider\" }`."},
			{Name: "scope", Type: Dynamic, Description: "Per node or shared."},
			{Name: "key", Type: String},
			{Name: "profile", Type: String},
			{Name: "renew", Type: Dynamic},
			{Name: "preferred_chain", Type: String},
			{Name: "install", Type: String},
			{Name: "precheck", Type: Bool},
		},
	},
	{
		TypeName:    "alert_rule",
		Manifest:    "AlertRule",
		Description: "An alert rule: a condition (one condition or an all/any/not tree), how long it must hold, the severity and the notification targets.",
		Fields: []Field{
			{Name: "condition", Type: Dynamic, Required: true, Description: "Condition in the server's JSON shape: one condition (`{ kind = \"node_metric\", metric = \"cpu\", op = \"gt\", value = 90 }`) or a tree (`{ kind = \"all\", of = [{ kind = \"node_metric\", metric = \"cpu\", op = \"gt\", value = 90, for_secs = 300 }, { kind = \"node_link_down\" }] }` — `all`, `any`, `not`; terms take `for_secs`, `on = \"host\"` and `within_secs`)."},
			{Name: "for_secs", Type: Int, Description: "Seconds the condition must hold before it fires (0-86400)."},
			{Name: "severity", Type: String, Required: true, Description: "`info`, `warning` or `critical`."},
			{Name: "targets", Type: StringList, Required: true, Description: "Notification target names (0-16; empty: shown on screen only)."},
			{Name: "repeat_secs", Type: Int, Description: "Repeat a firing alert this often (0: never; default 14400)."},
			{Name: "send_resolved", Type: Bool, Description: "Notify when it resolves (default true)."},
			{Name: "nodes", Type: StringList, Description: "Only these nodes (names)."},
			{Name: "vms", Type: StringList, Description: "Only these VMs (names; VM conditions)."},
			{Name: "enabled", Type: Bool, Description: "Evaluate the rule (default true)."},
		},
	},
	{
		TypeName:    "ha_check",
		Manifest:    "HaCheck",
		Description: "An HA health check: what each node checks (a link, ping targets or a pool, or several conditions joined with all/any/not) and what the leader does when it fails on a node.",
		Fields: []Field{
			{Name: "role", Type: String, Required: true, Description: "`management`, `storage`, `vm` or `node` (the whole node: all its HA VMs)."},
			{Name: "target", Type: Dynamic, Description: "What to check, e.g. `{ kind = \"link\", iface = \"bond0\" }`, `{ kind = \"ping\", addresses = [\"10.0.0.1\"] }` or `{ kind = \"pool\", name = \"ceph-rbd\" }`. Give `target` or `when`, not both."},
			{Name: "when", Type: Dynamic, Description: "Several conditions instead of `target` (a condition that holds means a failure): `{ kind = \"any\", of = [{ kind = \"power_off\" }, { kind = \"all\", of = [{ kind = \"link\", iface = \"bond0\" }, { kind = \"pool\", name = \"ceph-rbd\" }] }] }` — `all`, `any`, `not`; leaves `link`, `ping`, `pool`, `cluster_link`, `hardware` and `power_off`. With `fence` or `restart_elsewhere` every branch needs a failed link, ping, pool or cluster link, or power_off."},
			{Name: "on_fail", Type: String, Description: "`warn`, `migrate`, `restart_elsewhere` or `fence` (default: the role's)."},
			{Name: "grace_secs", Type: Int, Description: "Seconds a failure must last before acting (10-600; at least 30 for a `when` check that fences or restarts elsewhere)."},
			{Name: "nodes", Type: Dynamic, Description: "Per-node targets, e.g. `{ svc02 = { kind = \"link\", iface = \"eno2\" } }` (not with `when`)."},
			{Name: "enabled", Type: Bool, Description: "Run the check (default true)."},
			{Name: "observe", Type: Bool, Description: "Observe mode (`when` checks only): record what the leader would have done instead of doing it (default false)."},
		},
	},
	{
		TypeName:    "node_hardware",
		Manifest:    "NodeHardware",
		Description: "Hardware monitoring of one node (the name is the node's name): the BMC the node reads its sensors from (Redfish, IPMI over LAN or the node's power fencing method), host IPMI and SMART, and parts to ignore. Give the BMC password with `bmc_password_wo`; a read-only BMC account is recommended.",
		Fields: []Field{
			{Name: "bmc", Type: Dynamic, Description: "BMC: `{ kind = \"redfish\", url = \"https://10.0.9.11\", user = \"monitor\", insecure = true }`, `{ kind = \"ipmi\", address = \"10.0.9.11\", user = \"monitor\" }` or `{ kind = \"from_fence\" }` (the password goes in `bmc_password_wo`)."},
			{Name: "inband_ipmi", Type: Bool, Description: "Read sensors through the host's /dev/ipmi0 when it is there (default true)."},
			{Name: "smart", Type: Bool, Description: "Read disk SMART with smartctl (default true)."},
			{Name: "ignore", Type: StringList, Description: "Part ids to ignore (up to 32, e.g. an empty PSU slot `PSU3`): shown as ok, never alert."},
			{Name: "power", Type: Dynamic, Description: "Power reading: `{ source = \"auto\", idle_w = 120, max_w = 450, rapl_overhead_w = 40 }` — source `auto` (default), `bmc`, `ipmi_inband`, `hwmon`, `rapl`, `model` or `none`; `model` needs `idle_w` and `max_w`. Needs every node to know `power-metrics`."},
		},
		Secrets: []Secret{
			{Attribute: "bmc_password_wo", Path: "bmc.password", Description: "BMC password (write-only: never stored in the state). Sent on create and when `bmc_password_wo_version` changes."},
		},
	},
}

// KindByType finds a kind by its TypeName.
func KindByType(name string) *Kind {
	for _, k := range Kinds {
		if k.TypeName == name {
			return k
		}
	}
	return nil
}
