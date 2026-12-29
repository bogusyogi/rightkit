class ExampleCli < Formula
  desc "Reads and marks up documents"
  homepage "https://example.com/app"
  version "1.2.3"
  license "AGPL-3.0-only"

  on_macos do
    on_arm do
      url "https://github.com/example/app/releases/download/v1.2.3/example-1.2.3-macos-arm64.tar.xz"
      sha256 "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/example/app/releases/download/v1.2.3/example-1.2.3-linux-arm64.tar.xz"
      sha256 "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    end
    on_intel do
      url "https://github.com/example/app/releases/download/v1.2.3/example-1.2.3-linux-x86_64.tar.xz"
      sha256 "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    end
  end

  def install
    libexec.install Dir["*"]
    bin.install_symlink libexec/"bin/example"
  end

  test do
    system bin/"example", "--version"
  end
end
