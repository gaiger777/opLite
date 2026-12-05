{{- define "orbivisor-ccm.name" -}}orbivisor-ccm{{- end -}}

{{- define "orbivisor-ccm.labels" -}}
app.kubernetes.io/name: orbivisor-ccm
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "orbivisor-ccm.selector" -}}
app.kubernetes.io/name: orbivisor-ccm
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}
