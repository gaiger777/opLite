resource "orbivisor_alert_rule" "node_overload" {
  name     = "node-overload"
  severity = "warning"
  targets  = ["ops"]
  # node.cpu > 90 for 5m and (node.mem_percent > 95 or node_link_down)
  condition = {
    kind = "all"
    of = [
      { kind = "node_metric", metric = "cpu", op = "gt", value = 90, for_secs = 300 },
      { kind = "any", of = [
        { kind = "node_metric", metric = "mem_percent", op = "gt", value = 95 },
        { kind = "node_link_down" },
      ] },
    ]
  }
}
