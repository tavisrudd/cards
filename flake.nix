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
          packages = [
            pkgs.cargo pkgs.rustc pkgs.clippy pkgs.rustfmt pkgs.git
            (pkgs.python3.withPackages (ps: [ ps.click ps.tiktoken ])) pkgs.util-linux
          ];
        };
      });
      packages = forAllSystems (pkgs:
        let
          source = pkgs.lib.cleanSourceWith {
            src = ./cards;
            filter = path: type:
              !(type == "directory" && builtins.elem (baseNameOf path)
                [ "target" "bench-results" "__pycache__" ]);
          };
          mkCards = fuse: pkgs.rustPlatform.buildRustPackage {
            pname = if fuse then "c-fuse" else "c";
            version = "0.1.0";
            src = source;
            cargoLock.lockFile = ./cards/Cargo.lock;
            buildFeatures = pkgs.lib.optional fuse "fuse";
            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = [ pkgs.git ];
            postInstall = ''
              ${pkgs.lib.optionalString fuse "mv $out/bin/c $out/bin/c-fuse"}
              wrapProgram "$out/bin/${if fuse then "c-fuse" else "c"}" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ pkgs.git ]}"
            '';
            meta.mainProgram = if fuse then "c-fuse" else "c";
          };
          c = mkCards false;
        in {
          inherit c;
          c-fuse = mkCards true;
          default = c;
        });
    };
}
