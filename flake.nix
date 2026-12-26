# On NixOS, and wherever Nix is installed:
#
#   nix run github:therajpoots/pulse-system-monitor
#   nix profile install github:therajpoots/pulse-system-monitor
{
  description = "Pulse, a system monitor for graphics card, processor, network, drives and battery";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      name = "pulse-system-monitor";

      # loaded when the window opens
      libraries = [
        pkgs.libGL
        pkgs.libxkbcommon
        pkgs.wayland
        (pkgs.libx11 or pkgs.xorg.libX11)
        (pkgs.libxcursor or pkgs.xorg.libXcursor)
        (pkgs.libxi or pkgs.xorg.libXi)
        (pkgs.libxrandr or pkgs.xorg.libXrandr)
      ];

      pulse = pkgs.rustPlatform.buildRustPackage {
        pname = name;
        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
        src = self;
        cargoLock.lockFile = ./Cargo.lock;
        nativeBuildInputs = [ pkgs.makeWrapper ];
        # every change is tested on GitHub
        doCheck = false;

        # the driver of a graphics card lies in a place of its own on NixOS
        postInstall = ''
          mv $out/bin/pulse $out/bin/${name}
          install -Dm644 assets/linux/${name}.desktop -t $out/share/applications
          for size in 48 128 256; do
            install -Dm644 assets/linux/$size.png $out/share/icons/hicolor/''${size}x$size/apps/${name}.png
          done
          wrapProgram $out/bin/${name} \
            --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath libraries}:/run/opengl-driver/lib \
            --suffix PATH : ${pkgs.lib.makeBinPath [ pkgs.curl pkgs.iw pkgs.libnotify ]}
        '';

        meta = {
          description = "System monitor for graphics card, processor, network, drives and battery";
          homepage = "https://github.com/therajpoots/${name}";
          license = pkgs.lib.licenses.mit;
          mainProgram = name;
          platforms = [ system ];
        };
      };
    in
    {
      packages.${system}.default = pulse;
      apps.${system}.default = {
        type = "app";
        program = "${pulse}/bin/${name}";
      };
    };
}
