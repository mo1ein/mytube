Name: mytube
Version: %{mytube_version}
Release: 1
Summary: Desktop library for local videos
License: LicenseRef-MyTube
URL: https://github.com/mo1ein/mytube
ExclusiveArch: x86_64
Requires: libglvnd-glx, libglvnd-egl, libX11, libXcursor, libXi, libXrandr
Requires: libxkbcommon, libxkbcommon-x11, libwayland-client
Requires: libmpv.so.2()(64bit), (ffmpeg-free or ffmpeg), python3 >= 3.10
Requires: /usr/bin/curl, ca-certificates, xdg-utils, zenity, polkit
Recommends: xdg-desktop-portal

# Package the same binary and verified tools as the other Linux installers.
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}

%description
Index, browse, organize, and play video files stored on local drives.

%install
mkdir -p "%{buildroot}"
cp -a "%{mytube_payload}/usr" "%{buildroot}/"

%files
%{_bindir}/mytube
/usr/lib/mytube/
%{_datadir}/applications/mytube.desktop
%{_datadir}/icons/hicolor/256x256/apps/mytube.png
%{_datadir}/doc/mytube/
