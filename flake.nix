{
  description = "Project-local Org C-card CLI";

  inputs.nixpkgs.url = "nixpkgs";
  inputs.org-view.url = "git+file:///home/tavis/src/org-view";
  inputs.org-view.inputs.nixpkgs.follows = "nixpkgs";

  outputs = { self, nixpkgs, org-view }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in {
      packages = forAllSystems (pkgs:
        let
          orgPreview = org-view.packages.${pkgs.stdenv.hostPlatform.system}.default;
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
              orgPreview
            ];
          };
        in {
          inherit c;
          default = c;
        });
    };
}
