# Whole A100s (10de:20b5) passed through to VMs.
resource "orbivisor_gpu_pool" "a100" {
  name   = "a100"
  mode   = "passthrough"
  select = { vendor_id = "10de", device_ids = ["20b5"] }
}

# L40S time-sliced vGPU on the GPU node group, two types allowed.
resource "orbivisor_gpu_pool" "l40s" {
  name       = "l40s"
  mode       = "vgpu"
  select     = { vendor_id = "10de", device_ids = ["26b9"], node_group = orbivisor_node_group.gpu.name }
  vgpu_types = ["L40S-4Q", "L40S-12Q"]
}

# A VM with one L40S-4Q vGPU; a drain shuts it down and starts it on another GPU node.
resource "orbivisor_vm" "render01" {
  name       = "render01"
  state      = "running"
  cpu        = { cores = 8 }
  memory_mib = 32768
  machine    = "q35"
  gpus       = [{ pool = orbivisor_gpu_pool.l40s.name, profile = "L40S-4Q" }]
  gpu_policy = "restart"
  placement  = { node_group = orbivisor_node_group.gpu.name }
}
