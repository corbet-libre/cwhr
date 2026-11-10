# Nix packaging for cwhr (the package infra's flake input provides; no publication, nothing public).
{
  description = "cwhr: part of the desk suite (cddc, ckvm, cwhr, cdsk)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (import nixpkgs {
            inherit system;
            # FSL is "unfree" to nixpkgs: allow exactly this package.
            config.allowUnfreePredicate = pkg: nixpkgs.lib.getName pkg == "cwhr";
          })
        );
      version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
    in
    {
      packages = forAllSystems (pkgs: rec {
        cwhr = pkgs.rustPlatform.buildRustPackage {
          pname = "cwhr";
          inherit version;
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          # The tests run in the repository's own CI (ccid); several are timing tests (debounce,
          # deadlines) and the infra gates build this on loaded hosts.
          doCheck = false;
          postInstall = ''
            install -Dm644 LICENSE.md "$out/share/licenses/cwhr/LICENSE.md"
          '';
          meta = {
            description = "cwhr, part of the desk suite";
            license = {
              fullName = "Functional Source License, Version 1.1, ALv2 Future License";
              url = "https://fsl.software/FSL-1.1-ALv2.template.md";
              free = false;
              redistributable = true;
            };
            mainProgram = "cwhr";
          };
        };
        default = cwhr;
      });
    };
}
