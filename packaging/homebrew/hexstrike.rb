class Hexstrike < Formula
  desc "HexStrike AI tools server and MCP server"
  homepage "https://github.com/liusc45/hexstrike-ai-rs"
  version "__VERSION__"
  license :mit_license

  on_macos do
    on_arm do
      url "https://github.com/liusc45/hexstrike-ai-rs/releases/download/v__VERSION__/hexstrike-__VERSION__-aarch64-apple-darwin.tar.gz"
      sha256 "__SHA256_ARM64__"
    end

    on_intel do
      url "https://github.com/liusc45/hexstrike-ai-rs/releases/download/v__VERSION__/hexstrike-__VERSION__-x86_64-apple-darwin.tar.gz"
      sha256 "__SHA256_X86_64__"
    end
  end

  def install
    bin.install "hexstrike"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/hexstrike --version")
  end
end
