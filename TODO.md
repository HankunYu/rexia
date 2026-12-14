# Deferred work

These are future tasks and considerations; none are being implemented yet.

- [ ] Implement QR-code device pairing (`client.pair_device`). This is a required
  parity feature, not a Linux exclusion. Manually adding a host remains a
  workaround, not a replacement for pairing.

- [ ] Consider hosting apt, dnf, and pacman repositories or an AUR package, so
  system updates include Rexia alongside its in-app updates.
- [ ] Consider optional custom themes as an override of Noctalia's live theme,
  while retaining Noctalia-following behavior as the default. Decide the theme
  format, import support, and behavior without Noctalia before implementation.
