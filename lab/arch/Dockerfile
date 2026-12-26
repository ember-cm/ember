FROM archlinux:base
RUN pacman -Sy --noconfirm --needed fakeroot \
    && useradd -m builder \
    && install -d -o builder /srv/repo \
    && for probe in ember-probe:1.0 ember-probe:2.0 ember-extra:1.0; do \
         name=${probe%:*}; version=${probe#*:}; dir=/home/builder/$name-$version; \
         install -d -o builder "$dir"; \
         printf '%s\n' "pkgname=$name" "pkgver=$version" 'pkgrel=1' "pkgdesc=\"A package for Ember's tests\"" \
           'arch=(any)' 'license=(MIT)' 'options=(!strip !debug)' \
           'package() { mkdir -p "$pkgdir/usr/share/$pkgname"; echo "$pkgver" > "$pkgdir/usr/share/$pkgname/version"; }' \
           > "$dir/PKGBUILD"; \
         su builder -c "cd $dir && PKGDEST=/srv/repo makepkg -s --noconfirm >/dev/null"; \
       done \
    && su builder -c 'repo-add -q /srv/repo/lab.db.tar.gz /srv/repo/ember-extra-1.0-1-any.pkg.tar.zst /srv/repo/ember-probe-2.0-1-any.pkg.tar.zst' \
    && pacman -Rns --noconfirm fakeroot \
    && userdel -r builder \
    && sed -i '/^\[core\]/,$d' /etc/pacman.conf \
    && printf '[lab]\nSigLevel = Optional TrustAll\nServer = file:///srv/repo\n' >> /etc/pacman.conf \
    && rm -rf /var/lib/pacman/sync/* /var/cache/pacman/pkg/* \
    && pacman -Sy
CMD ["sleep", "infinity"]
