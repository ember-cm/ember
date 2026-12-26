ARG IMAGE=fedora:45
FROM ${IMAGE}
COPY probe.spec /tmp/probe.spec
RUN dnf install -y rpm-build createrepo_c \
    && for probe in ember-probe:1.0 ember-probe:2.0 ember-extra:1.0; do \
         rpmbuild -bb --quiet --define "probe_name ${probe%:*}" --define "probe_version ${probe#*:}" \
           --define "_rpmdir /srv/repo" --define "_build_name_fmt %%{NAME}-%%{VERSION}.rpm" /tmp/probe.spec; \
       done \
    && createrepo_c --quiet /srv/repo \
    && dnf remove -y rpm-build createrepo_c \
    && rm -rf /etc/yum.repos.d/* /tmp/probe.spec /root/rpmbuild \
    && printf '[lab]\nname=lab\nbaseurl=file:///srv/repo\ngpgcheck=0\n' > /etc/yum.repos.d/lab.repo \
    && sed -i '/^\[main\]/a reposdir=/etc/yum.repos.d' /etc/dnf/dnf.conf \
    && dnf clean all
CMD ["sleep", "infinity"]
