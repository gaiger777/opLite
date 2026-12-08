# Every node with a GPU; other VMs go there only when nothing else fits.
resource "orbivisor_node_group" "gpu" {
  name        = "gpu"
  description = "GPU nodes"
  auto_gpu    = {}
  reserve     = { "for" = "gpu", mode = "soft", weight = 80 }
}
