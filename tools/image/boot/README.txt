neomaster @VERSION@ for the Bang & Olufsen BeoMaster 5
https://github.com/toresbe/neomaster

This stick boots the BeoMaster 5 into neomaster, an open-source replacement for its panel
software. It never writes to the BeoMaster's internal disk: B&O's font and images are read
from it, read-only, if they are there. Take the stick out and the BeoMaster boots its own
software as before.

Files you can add on this partition (it is readable from Windows, macOS and Linux):

  neomaster.env     settings for neomaster: copy neomaster.env.example and edit it.
  authorized_keys   SSH public keys, one per line. With this file present, the BeoMaster
                    accepts SSH logins as root with those keys (no passwords, ever).

Settings changed on the panel, SSH host keys and logs are kept on the stick's third
partition (nm-data), which grows to fill the stick the first time it boots.
