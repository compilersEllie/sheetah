# Installs sheetah-tui. crates.io is Sheetah's main distribution; on
# Ubuntu/Debian this cookbook installs the published .deb release artifact.
#
# Options:
#   node['sheetah_tui']['version']  - version to install (default '0.1.0')
#   node['sheetah_tui']['deb_url']  - URL/path to sheetah-tui_*.deb
version = node['sheetah_tui']['version'] || '0.1.0'
deb_url = node['sheetah_tui']['deb_url'] ||
          "https://github.com/compilersEllie/sheetah/releases/download/#{version}/sheetah-tui_#{version}-1_amd64.deb"

apt_package 'sheetah-tui' do
  source deb_url
  action :install
end
