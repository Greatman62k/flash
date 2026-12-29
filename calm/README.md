# Flash architecture model

The CALM 1.4 model is in `flash.architecture.json`. Validate it with the local control-document mapping:

```sh
npx @finos/calm-cli@1.78.1 validate -a calm/flash.architecture.json --strict -f pretty \
  --url-to-local-file-mapping calm/url-to-local-file-mapping.json
```

The mapping is needed because the model's control requirement and configuration references are repo-relative, while
CALM CLI 1.78.1 otherwise treats them as absolute URLs. Generate the Docusaurus documentation with:

```sh
npx @finos/calm-cli@1.78.1 docify -a calm/flash.architecture.json -o calm/site
```
