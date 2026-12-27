{
  description = "A semantic Git merge driver with a safe manual-conflict fallback";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      supportedSystems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f:
        nixpkgs.lib.genAttrs supportedSystems (system:
          f {
            pkgs = import nixpkgs { inherit system; };
          });
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in
    {
      packages = forAllSystems ({ pkgs }: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "git-weld";
          version = cargoToml.workspace.package.version;
          src = self;

          cargoLock = {
            lockFile = ./Cargo.lock;
          };

          cargoBuildFlags = [ "--package" "git-weld" "--locked" ];
          cargoTestFlags = [ "--workspace" "--locked" ];

          nativeCheckInputs = [ pkgs.git ];

          # No cmake or OpenSSL needed: TLS uses rustls with ring.
          # Tests run real Git commands in disposable repositories.
          preCheck = ''
            export HOME="$TMPDIR"
            git config --global user.name "nix-check"
            git config --global user.email "nix-check@example.invalid"
          '';

          meta = with pkgs.lib; {
            description = "A semantic Git merge driver with a safe manual-conflict fallback";
            homepage = "https://giripriyadarshan.github.io/git-weld/";
            license = licenses.mit;
            mainProgram = "git-weld";
            platforms = platforms.unix;
          };
        };
      });

      devShells = forAllSystems ({ pkgs }: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            cargo-audit
            clippy
            git
            mdbook
            rust-analyzer
            rustc
            rustfmt
          ];
        };
      });
    };
}
