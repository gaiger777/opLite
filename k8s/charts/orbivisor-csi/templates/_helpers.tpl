{{- define "orbivisor-csi.labels" -}}
app.kubernetes.io/name: orbivisor-csi
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end }}

{{- define "orbivisor-csi.tag" -}}
{{ .Values.image.tag | default .Chart.AppVersion }}
{{- end }}

{{- define "orbivisor-csi.sidecar" -}}
{{ printf "%s:%s" .image .tag }}
{{- end }}

{{- define "orbivisor-csi.region" -}}
{{ required "region is required: the Orbivisor cluster name (the orbivisor-csi Secret's region)" .Values.region }}
{{- end }}

{{- define "orbivisor-csi.containerSecurity" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop: [ALL]
{{- end }}
