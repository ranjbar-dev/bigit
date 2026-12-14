<!-- prompt: ci_convert v1 -->
Task: convert a {{from}} CI configuration into a BiGit `.bigit-ci.yml` for project
{{project}}.

BiGit CI reads a GitLab CI compatible YAML subset: `stages`, `variables`, `default`,
`workflow:rules`, `include:local`, and jobs with `stage`, `image`, `services`, `script`,
`before_script`, `after_script`, `rules`, `needs`, `artifacts`, `cache`, `parallel`,
`tags`, `timeout`, `retry`, `allow_failure`, `when` and `environment`. Write the converted
configuration in `yaml`, and in `notes` list everything that could not be converted
exactly. Never put secrets in the YAML: refer to CI/CD variables instead.

{{context}}
