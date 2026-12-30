#!/usr/bin/env bash
# Zero-dependency VS Code extension (.vsix) packager for editors/vscode/.
# Produces an Open Packaging Conventions archive matching VS Code / Open VSX
# expectations without pulling npm packages from the network.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
ext_dir="${repo}/editors/vscode"
out_dir="${1:-${repo}/dist}"
mkdir -p "$out_dir"

for tool in jq zip; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "package_vsix.sh requires '$tool' on PATH" >&2
    exit 1
  fi
done

pkg_json="${ext_dir}/package.json"
name="$(jq -r '.name' "$pkg_json")"
publisher="$(jq -r '.publisher' "$pkg_json")"
version="$(jq -r '.version' "$pkg_json")"
display_name="$(jq -r '.displayName' "$pkg_json")"
description="$(jq -r '.description' "$pkg_json")"
vscode_engine="$(jq -r '.engines.vscode' "$pkg_json")"
categories="$(jq -r '.categories | join(",")' "$pkg_json")"

xml_escape() {
  printf '%s' "$1" | sed 's/&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g; s/"/\&quot;/g'
}

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "${stage}/extension/syntaxes"

cp "${ext_dir}/package.json" \
   "${ext_dir}/extension.js" \
   "${ext_dir}/language-configuration.json" \
   "${stage}/extension/"
cp "${ext_dir}/syntaxes/lust.tmLanguage.json" "${stage}/extension/syntaxes/"
cp "${ext_dir}/icon.png" "${stage}/extension/icon.png"
cp "${repo}/LICENSE" "${stage}/extension/LICENSE"
cp "${repo}/README.md" "${stage}/extension/README.md"

cat > "${stage}/[Content_Types].xml" <<'XML'
<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension=".json" ContentType="application/json"/>
  <Default Extension=".js" ContentType="application/javascript"/>
  <Default Extension=".md" ContentType="text/markdown"/>
  <Default Extension=".png" ContentType="image/png"/>
  <Default Extension=".vsixmanifest" ContentType="text/xml"/>
</Types>
XML

cat > "${stage}/extension.vsixmanifest" <<XML
<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
  <Metadata>
    <Identity Language="en-US" Id="$(xml_escape "$name")" Version="$(xml_escape "$version")" Publisher="$(xml_escape "$publisher")"/>
    <DisplayName>$(xml_escape "$display_name")</DisplayName>
    <Description xml:space="preserve">$(xml_escape "$description")</Description>
    <Categories>$(xml_escape "$categories")</Categories>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="$(xml_escape "$vscode_engine")"/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionDependencies" Value=""/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionPack" Value=""/>
      <Property Id="Microsoft.VisualStudio.Code.ExtensionKind" Value="workspace"/>
    </Properties>
    <License>extension/LICENSE</License>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.Details" Path="extension/README.md" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Content.License" Path="extension/LICENSE" Addressable="true"/>
    <Asset Type="Microsoft.VisualStudio.Services.Icons.Default" Path="extension/icon.png" Addressable="true"/>
  </Assets>
</PackageManifest>
XML

vsix_name="${name}-${version}.vsix"
vsix_path="$(cd "$out_dir" && pwd)/${vsix_name}"
rm -f "$vsix_path" "${vsix_path}.sha256"
(
  cd "$stage"
  zip -rqX "$vsix_path" '[Content_Types].xml' extension.vsixmanifest extension
)
(
  cd "$(dirname "$vsix_path")"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$vsix_name"
  else
    shasum -a 256 "$vsix_name"
  fi > "${vsix_name}.sha256"
)
echo "packaged ${vsix_path}"
