# ufw

Ember modules for the ufw firewall: `ufw.rule` adds and deletes rules,
`ufw.firewall` turns the firewall on or off and sets its defaults. ufw
itself decides whether a rule exists already, so a rule written in another
form that ufw sees as the same is not added twice.

```yaml
# ember.yml
modules:
  ufw: {source: github.com/ember-cm/ember/ufw, version: 0.1.0}
```

## ufw.rule

```yaml
- ufw.rule:
    port: "22"
    proto: tcp
    from: 10.0.0.0/8
    comment: ssh from the office
  become: true
```

<!-- ember:args rule -->
| Argument | Type | Default | |
|---|---|---|---|
| `rule` | `allow`, `deny`, `reject`, `limit` | `allow` | what the rule does with matching traffic |
| `direction` | `in`, `out` | `in` | incoming or outgoing traffic |
| `port` | text |  | a port such as `22`, a range such as `8000:8100` or a list such as `80,443`; a range or list needs `proto` |
| `proto` | `any`, `tcp`, `udp` | `any` | the protocol |
| `from` | text | `any` | the source address or network, such as `10.0.0.0/8` |
| `to` | text | `any` | the destination address or network |
| `interface` | text |  | the network interface, such as `eth0` |
| `comment` | text |  | a comment stored with the rule |
| `state` | `present`, `absent` | `present` | `present` adds the rule, `absent` deletes it |
<!-- /ember -->

Check mode asks ufw with `--dry-run`, which changes nothing.

<!-- ember:capabilities rule -->
| | |
|---|---|
| run | `ufw` |
| run in check mode | `ufw --dry-run` |
<!-- /ember -->

## ufw.firewall

```yaml
- ufw.firewall:
    incoming: deny
    outgoing: allow
    logging: low
    state: enabled
  become: true
```

<!-- ember:args firewall -->
| Argument | Type | Default | |
|---|---|---|---|
| `state` | `enabled`, `disabled` |  | `enabled` turns the firewall on and at boot, `disabled` turns it off |
| `incoming` | `allow`, `deny`, `reject` |  | the default for incoming traffic |
| `outgoing` | `allow`, `deny`, `reject` |  | the default for outgoing traffic |
| `routed` | `allow`, `deny`, `reject` |  | the default for routed traffic |
| `logging` | `off`, `low`, `medium`, `high`, `full` |  | how much ufw logs |
<!-- /ember -->

Add the rules that keep your own connection open, such as ssh, before
`state: enabled`.

<!-- ember:capabilities firewall -->
| | |
|---|---|
| read | `/etc/ufw/ufw.conf`, `/etc/default/ufw` |
| run | `ufw` |
<!-- /ember -->
