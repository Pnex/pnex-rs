{{- define "station.image" -}}
{{- $repo := .image.repository | default .fallback -}}
{{- if .image.digest -}}{{ $repo }}@{{ .image.digest }}{{- else -}}{{ $repo }}:{{ .image.tag | default .tag }}{{- end -}}
{{- end }}
