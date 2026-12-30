{
  description = "Diascope — private, folder-native photo and video gallery";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f {
            pkgs = import nixpkgs { inherit system; };
          }
        );
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in
    {
      packages = forAllSystems (
        { pkgs }:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            xorg.libX11
            xorg.libXcursor
            xorg.libXi
            xorg.libXrandr
            vulkan-loader
            libGL
            libheif
          ];
          diascope = pkgs.rustPlatform.buildRustPackage {
            pname = "diascope";
            version = cargoToml.package.version;
            src = self;

            cargoLock.lockFile = ./Cargo.lock;
            doCheck = false;

            nativeBuildInputs = with pkgs; [
              makeWrapper
              pkg-config
            ];

            buildInputs = runtimeLibs;

            postInstall = ''
              install -Dm644 packaging/linux/io.github.novakr12.Diascope.desktop \
                "$out/share/applications/io.github.novakr12.Diascope.desktop"
              install -Dm644 packaging/linux/io.github.novakr12.Diascope.metainfo.xml \
                "$out/share/metainfo/io.github.novakr12.Diascope.metainfo.xml"
              install -Dm644 web/icon.svg \
                "$out/share/icons/hicolor/scalable/apps/io.github.novakr12.Diascope.svg"
              install -Dm644 LICENSE "$out/share/licenses/diascope/LICENSE"
            '';

            postFixup = ''
              wrapProgram "$out/bin/diascope" \
                --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}" \
                --prefix PATH : "${pkgs.lib.makeBinPath [ pkgs.ffmpeg ]}"
            '';

            meta = with pkgs.lib; {
              description = "Private, folder-native photo and video gallery";
              homepage = "https://github.com/novakr12/diascope";
              license = licenses.agpl3Plus;
              platforms = platforms.linux;
              mainProgram = "diascope";
            };
          };
        in
        {
          inherit diascope;
          default = diascope;
        }
      );

      apps = forAllSystems (
        { pkgs }:
        {
          default = {
            type = "app";
            program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/diascope";
          };
        }
      );

      devShells = forAllSystems (
        { pkgs }:
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
            ];
          };
        }
      );
    };
}
