{
  description = "kitest dev shell";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    let
      forAllSystems = nixpkgs.lib.genAttrs nixpkgs.lib.systems.flakeExposed;
    in
    {
      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          # Releases up to 47 retry a rejected time step from the failed attempt,
          # so one NaN ends the run. Drop the patch once a release has the fix.
          ngspice = pkgs.ngspice.overrideAttrs (old: {
            patches = (old.patches or [ ]) ++ [ ./nix/ngspice-retry-from-accepted-solution.patch ];
          });
          # Every Python dependency comes from nixpkgs: matplotlib backs
          # kitest.scope, pytest runs the tests, mkdocs builds the docs site,
          # maturin builds release wheels.
          pythonEnv = pkgs.python3.withPackages (ps: [
            ps.matplotlib
            ps.pytest
            ps.pytest-xdist
            ps.mkdocs
            ps.mkdocs-material
            ps.mkdocstrings
            ps.mkdocstrings-python
          ]);
        in
        {
          default = pkgs.mkShell {
            packages = [
              ngspice
            ]
            ++ (with pkgs; [
              git
              gnumake
              nixfmt
              rustc
              cargo
              clippy
              rustfmt
              rust-analyzer
              # lldb-dap: the DAP adapter helix drives for `:debug-start`.
              lldb
              pythonEnv
              maturin
              kicad-small
            ]);

            # kitest-scope's window loads these at run time (eframe dlopens
            # OpenGL and the Wayland or X11 client libraries), so they are put
            # on the loader path rather than linked.
            env.LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (
              with pkgs;
              [
                libGL
                libxkbcommon
                wayland
                libx11
                libxcursor
                libxi
                libxrandr
                vulkan-loader
              ]
            );
          };
        }
      );
    };
}
