{
  description = "Project-local Org C-card CLI";

  inputs.nixpkgs.url = "nixpkgs";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [ (pkgs.python3.withPackages (ps: [ ps.click ps.tiktoken ])) pkgs.util-linux ];
        };
      });
      packages = forAllSystems (pkgs:
        let
          c = pkgs.symlinkJoin {
            name = "c";
            paths = [
              (pkgs.writeShellScriptBin "c" ''
                export PATH="${pkgs.lib.getBin pkgs.util-linux}/bin:$PATH"
                exec "${pkgs.python3.withPackages (ps: [ ps.click ps.tiktoken ])}/bin/python3" "${./bin}/cards.py" "$@"
              '')
            ];
          };
        in {
          inherit c;
          c-fuse = pkgs.writeShellScriptBin "c-fuse" ''
            export PATH="${pkgs.lib.getBin pkgs.util-linux}/bin:$PATH"
            exec "${pkgs.python3.withPackages (ps: [ ps.click ps.tiktoken ps.pyfuse3 ps.trio ])}/bin/python3" "${./bin}/cards.py" "$@"
          '';
          default = c;
        });
    };
}
