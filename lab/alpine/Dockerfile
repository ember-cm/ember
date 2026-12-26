ARG IMAGE=alpine:3.23
FROM ${IMAGE}
RUN apk add --no-cache abuild \
    && abuild-keygen -a -n -q && cp /root/.abuild/*.rsa.pub /etc/apk/keys/ \
    && for probe in ember-probe:1.0 ember-probe:2.0 ember-extra:1.0; do \
         name=${probe%:*}; version=${probe#*:}; dir=/build/lab/$name; mkdir -p "$dir"; \
         printf '%s\n' "pkgname=$name" "pkgver=$version" 'pkgrel=0' "pkgdesc=\"A package for Ember's tests\"" \
           'url="https://example.org"' 'arch="noarch"' 'license="MIT"' 'options="!check"' \
           'package() { mkdir -p "$pkgdir/usr/share/$pkgname"; echo "$pkgver" > "$pkgdir/usr/share/$pkgname/version"; }' \
           > "$dir/APKBUILD"; \
         (cd "$dir" && REPODEST=/srv/repo abuild -F -d -q); \
       done \
    && apk del abuild \
    && rm -rf /build /root/.abuild \
    && echo /srv/repo/lab > /etc/apk/repositories
CMD ["sleep", "infinity"]
