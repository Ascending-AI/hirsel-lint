{
  description = "Dead code analysis and idiom lints for Hirsel workspaces";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The same tag Cargo.toml names for the parser; the build refuses a mismatch.
    hirsel = {
      url = "github:hirsel-lang/hirsel/v0.4.4-pre";
      flake = false;
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      hirsel,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
        "x86_64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      manifest = (nixpkgs.lib.importTOML ./Cargo.toml).package;
      package =
        pkgs:
        assert nixpkgs.lib.assertMsg (nixpkgs.lib.hasInfix hirsel.rev (builtins.readFile ./Cargo.lock))
          "flake.lock and Cargo.lock pin different hirsel revisions; update both together";
        pkgs.rustPlatform.buildRustPackage {
          pname = manifest.name;
          version = manifest.version;
          src = nixpkgs.lib.fileset.toSource {
            root = ./.;
            fileset = nixpkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
              ./tests
            ];
          };
          # The parser comes from the hirsel repository at the revision Cargo.lock pins.
          cargoLock = {
            lockFile = ./Cargo.lock;
            allowBuiltinFetchGit = true;
          };
          # hirsel-core-ids embeds one file from the repository root, which a vendored copy
          # of the crate alone does not carry; put it where its relative path resolves.
          preBuild = ''
            mkdir -p "$NIX_BUILD_TOP/docs/spec"
            cp ${hirsel}/docs/spec/package-minimum-base "$NIX_BUILD_TOP/docs/spec/"
          '';
          meta = {
            description = manifest.description;
            homepage = manifest.repository;
            license = nixpkgs.lib.licenses.mit;
            mainProgram = "hirsel-lint";
          };
        };
    in
    {
      packages = forAllSystems (pkgs: rec {
        hirsel-lint = package pkgs;
        default = hirsel-lint;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.default;
        };
      });

      overlays.default = final: _prev: { hirsel-lint = package final; };

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = [
            pkgs.clippy
            pkgs.rustfmt
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-rfc-style);
    };
}
