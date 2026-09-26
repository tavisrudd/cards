{
  description = "Project-local Org C-card CLI";

  inputs.nixpkgs.url = "nixpkgs";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in {
      packages = forAllSystems (pkgs:
        let
          orgPreview = pkgs.rustPlatform.buildRustPackage {
            pname = "c-org-preview";
            version = "0.1.0";
            src = ./spikes/org-preview;
            cargoLock.lockFile = ./spikes/org-preview/Cargo.lock;
          };
          c = pkgs.symlinkJoin {
            name = "c";
            paths = [
              (pkgs.writeShellScriptBin "c" ''
                export C_AGENT_INIT="${./emacs/agent-init.el}"
                export C_ORG_PREVIEW_RUST="${orgPreview}/bin/c-org-preview"
                export C_BAT_CACHE_HOME="${pkgs.bat}"
                export PATH="${pkgs.fzf}/bin:${pkgs.bat}/bin:${pkgs.less}/bin:$PATH"
                exec "${pkgs.python3}/bin/python3" "${./bin}/cards.py" "$@"
              '')
              (pkgs.runCommand "org-view-aliases" { } ''
                mkdir -p "$out/bin"
                ln -s "${orgPreview}/bin/c-org-preview" "$out/bin/org-view"
                ln -s "${orgPreview}/bin/c-org-preview" "$out/bin/ov"
              '')
            ];
          };
        in {
          inherit c;
          default = c;
        });
    };
}
