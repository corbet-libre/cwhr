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
            license = nixpkgs.lib.licenses.lgpl3Only;
            mainProgram = "cwhr";
          };
        };
        default = cwhr;
      });
    };
}
