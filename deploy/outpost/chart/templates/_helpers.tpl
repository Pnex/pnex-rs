{{- /* What the policy reads in the cluster, as JSON: one entry per action. Both the rights and
the token of the pod come from here, so one never goes without the other. */ -}}
{{- define "outpost.clusterReads" -}}
{{- $policy := fromYaml .Values.policy }}
{{- $reads := list }}
{{- range $policy.actions }}
{{- $target := get ($policy.targets | default dict) .target | default dict }}
{{- if eq ($target.kind | default "") "kubernetes" }}
{{- $reads = append $reads (dict "namespace" $target.namespace "use" .use "resource" (.resource | default "pods") "argv" .argv "container" .container) }}
{{- end }}
{{- end }}
{{- dict "reads" $reads | toJson }}
{{- end }}
