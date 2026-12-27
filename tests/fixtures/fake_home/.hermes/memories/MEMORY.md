ufw default-deny drops DHCP on virbr0, so VMs get no IP. Fix: ufw allow in on virbr0 to any port 67 proto udp.
§
Agent VMs run Ubuntu 24.04 with 1 vCPU and 2 GiB each.