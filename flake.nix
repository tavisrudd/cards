{
  description = "c: project-local Org task cards for people and coding agents";

  inputs.nixpkgs.url = "nixpkgs";
  # Nixpkgs 26.11 removed Intel macOS; keep that platform on 26.05.
  inputs.nixpkgs-intel-darwin.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";

  outputs = { self, nixpkgs, nixpkgs-intel-darwin }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system:
        f (if system == "x86_64-darwin"
          then nixpkgs-intel-darwin.legacyPackages.${system}
          else nixpkgs.legacyPackages.${system}));
    in {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo pkgs.rustc pkgs.clippy pkgs.rustfmt pkgs.git
          ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.util-linux ];
        };
      });
      packages = forAllSystems (pkgs:
        let
          source = pkgs.lib.cleanSourceWith {
            src = ./.;
            filter = path: type:
              !(type == "directory" && (builtins.elem (baseNameOf path)
                [ "target" "bench-results" "__pycache__" ]
                || builtins.elem path (map toString [ ./notes ./docs ./.direnv ])));
          };
          # buildFeatures adds to the crate's default features (which include
          # socket-viewer); buildNoDefaultFeatures stays false.
          mkCards = name: features: pkgs.rustPlatform.buildRustPackage {
            pname = name;
            version = "0.1.0";
            src = source;
            cargoLock.lockFile = ./Cargo.lock;
            buildFeatures = features;
            nativeBuildInputs = [ pkgs.makeWrapper ];
            nativeCheckInputs = [ pkgs.git ];
            postInstall = ''
              ${pkgs.lib.optionalString (name != "c") "mv $out/bin/c $out/bin/${name}"}
              wrapProgram "$out/bin/${name}" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ pkgs.git ]}"
            '';
            meta = {
              mainProgram = name;
              license = pkgs.lib.licenses.mit;
            };
          };
          c = mkCards "c" [];
        in {
          inherit c;
          default = c;
        } // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          c-fuse = mkCards "c-fuse" [ "fuse" ];
        });
    };
}
