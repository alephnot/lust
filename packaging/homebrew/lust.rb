# Homebrew formula template for lust.
# Replace VERSION and the four SHA-256 placeholders from the matching GitHub
# Release `.sha256` files published by `.github/workflows/release.yml`.
class Lust < Formula
  desc "Rust-native Lisp compiler with explicit ownership, native codegen, and JSON/MCP/LSP tooling"
  homepage "https://github.com/alephnot/lust"
  version "VERSION"
  license :cannot_represent # MIT + NO CLAUDE License (MITNC-1.0)

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/alephnot/lust/releases/download/v#{version}/lust-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "SHA256_AARCH64_APPLE_DARWIN"
    else
      url "https://github.com/alephnot/lust/releases/download/v#{version}/lust-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "SHA256_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/alephnot/lust/releases/download/v#{version}/lust-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_AARCH64_UNKNOWN_LINUX_GNU"
    else
      url "https://github.com/alephnot/lust/releases/download/v#{version}/lust-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_X86_64_UNKNOWN_LINUX_GNU"
    end
  end

  def install
    bin.install "lust"
    doc.install "README.md", "SPEC.md"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/lust --version")
  end
end
