%global debug_package %{nil}

Name:           cellcraft
Version:        0.1.0
Release:        1%{?dist}
Summary:        Native, Jupyter-compatible notebook application

License:        MIT
URL:            https://github.com/sysnefo/cellcraft
# Tarball made with: git archive --prefix=cellcraft-0.1.0/ -o cellcraft-0.1.0.tar.gz HEAD
Source0:        %{name}-%{version}.tar.gz
# Crates.io dependencies, generated with:
#   cargo vendor vendor > vendor-config.toml
#   tar czf cellcraft-0.1.0-vendor.tar.gz vendor vendor-config.toml
Source1:        %{name}-%{version}-vendor.tar.gz

BuildRequires:  rust-packaging
BuildRequires:  cargo
BuildRequires:  rust

%description
A native desktop notebook application that talks to Jupyter kernels over ZeroMQ
and reads/writes standard .ipynb files. This is an experiment in AI-assisted
development, not a production tool.

%prep
%autosetup -n %{name}-%{version}
%cargo_prep

%build
%cargo_build

%install
install -Dpm 0755 %{_builddir}/%{name}-%{version}/target/release/cellcraft \
    %{buildroot}%{_bindir}/cellcraft
install -Dpm 0644 packaging/cellcraft.desktop \
    %{buildroot}%{_datadir}/applications/cellcraft.desktop
install -Dpm 0644 assets/icons/code.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/cellcraft.svg
%doc LICENSE README.md

%files
%{_bindir}/cellcraft
%{_datadir}/applications/cellcraft.desktop
%{_datadir}/icons/hicolor/scalable/apps/cellcraft.svg
%doc

%changelog
* Sun Dec 06 2026 CellCraft authors <account@sysnefo.com> - 0.1.0-1
- Initial package
