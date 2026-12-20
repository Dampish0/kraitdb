//! RFC 8446 sections 4 and 7. Both directions change keys independently.
use super::*;
use hello::Share;

fn body(msg: &[u8]) -> T<&[u8]> { msg.get(4..).ok_or(DECODE) }

fn derive(h: Hash, base: &Secret, label: &[u8], digest: &[u8]) -> T<Secret> {
    h.derive_secret(base.bytes(),label,digest).ok_or(INTERNAL)
}

struct Schedule {
    h: Hash,
    transcript: Transcript,
    master: Secret,
    client: Secret,
    server: Secret,
}

impl Schedule {
    fn new(h: Hash, transcript: Transcript, shared: &[u8]) -> T<Self> {
        let zeros = vec![0u8;h.size()];
        let empty = h.digest(b"");
        let early = h.extract(&zeros,&zeros);
        let salt = derive(h,&early,b"derived",&empty)?;
        let handshake = h.extract(salt.bytes(),shared);
        let digest = transcript.clone().finish();
        let server = derive(h,&handshake,b"s hs traffic",&digest)?;
        let client = derive(h,&handshake,b"c hs traffic",&digest)?;
        let salt = derive(h,&handshake,b"derived",&empty)?;
        let master = h.extract(salt.bytes(),&zeros);
        Ok(Self { h,transcript,master,client,server })
    }

    fn digest(&self) -> Vec<u8> { self.transcript.clone().finish() }

    fn proof(&self) -> Vec<u8> {
        let mut bytes = vec![32;64];
        bytes.extend_from_slice(b"TLS 1.3, server CertificateVerify\0");
        bytes.extend_from_slice(&self.digest());
        bytes
    }

    fn finished(&self, server: bool) -> T<Vec<u8>> {
        let key = if server { &self.server } else { &self.client };
        let mac = self.h.expand_label(key.bytes(),b"finished",b"",self.h.size()).ok_or(INTERNAL)?;
        message(20,&self.h.hmac(mac.bytes(),&self.digest()))
    }

    fn check(&mut self, msg: &[u8], server: bool) -> T<()> {
        if !crypto::equal(msg,&self.finished(server)?) { return Err(DECRYPT); }
        self.transcript.update(msg);
        Ok(())
    }

    fn application(&self, suite: u16) -> T<(Traffic,Traffic)> {
        let d = self.digest();
        let c = derive(self.h,&self.master,b"c ap traffic",&d)?;
        let s = derive(self.h,&self.master,b"s ap traffic",&d)?;
        Ok((Traffic::new(suite,c)?,Traffic::new(suite,s)?))
    }

    fn append(&mut self, flight: &mut Vec<u8>, msg: &[u8]) {
        self.transcript.update(msg);
        flight.extend_from_slice(msg);
    }
}

fn certificate(chain: &[Vec<u8>]) -> T<Vec<u8>> {
    let mut list = Vec::new();
    for der in chain {
        wrap(&mut list,3,der)?;
        put(&mut list,0);
    }
    let mut data = vec![0];
    wrap(&mut data,3,&list)?;
    message(11,&data)
}

fn chain(mut s: &[u8]) -> T<Vec<Vec<u8>>> {
    if byte(&mut s)? != 0 { return Err(INVALID); }
    let mut list = only(s,3)?;
    let mut result = Vec::new();
    while !list.is_empty() {
        if result.len() >= 16 { return Err(BAD_CERT); }
        let der = vector(&mut list,3)?;
        if der.is_empty() { return Err(DECODE); }
        if !vector(&mut list,2)?.is_empty() { return Err(UNSUPPORTED); }
        result.push(der.to_vec());
    }
    if result.is_empty() { return Err(DECODE); }
    Ok(result)
}

impl Stream {
    pub(super) fn server(&mut self, id: &Identity, direct: bool) -> T<()> {
        let first = self.next(1,true)?;
        let mut offer = hello::parse(body(&first)?,&id.suites,id.sig,direct)?;
        self.suite = offer.suite;
        let h = hash(self.suite);
        let mut transcript = h.start();
        let second;
        if offer.key.is_none() {
            let retry = offer.response(None)?;
            transcript.update(&message(254,&h.digest(&first))?);
            transcript.update(&retry);
            self.send(22,&retry)?;
            second = self.next(1,true)?;
            let next = hello::parse(body(&second)?,&id.suites,id.sig,direct)?;
            offer.retry(&next)?;
            offer = next;
            transcript.update(&second);
        } else { transcript.update(&first); }
        let share = Share::new(offer.group)?;
        let shared = share.shared(offer.key.ok_or(INVALID)?)?;
        let sh = offer.response(Some(&share))?;
        transcript.update(&sh);
        self.send(22,&sh)?;
        let mut keys = Schedule::new(h,transcript,shared.bytes())?;
        self.tx = Some(Traffic::from_secret(self.suite,&keys.server)?);
        self.rx = Some(Traffic::from_secret(self.suite,&keys.client)?);
        let mut flight = Vec::new();
        keys.append(&mut flight,&offer.encrypted()?);
        keys.append(&mut flight,&certificate(&id.chain)?);
        let mut proof = Vec::new();
        put(&mut proof,id.sig);
        wrap(&mut proof,2,&id.key.sign(&keys.proof()).ok_or(INTERNAL)?)?;
        keys.append(&mut flight,&message(15,&proof)?);
        let finished = keys.finished(true)?;
        keys.append(&mut flight,&finished);
        self.send(22,&flight)?;
        let (client,server) = keys.application(self.suite)?;
        self.tx = Some(server);
        keys.check(&self.next(20,true)?,false)?;
        self.rx = Some(client);
        self.endpoint = Some(id.endpoint.clone());
        self.sni = offer.name;
        Ok(())
    }

    pub(super) fn client(&mut self, host: &str, verify: &Verify) -> T<()> {
        let shares = [Share::new(29)?,Share::new(23)?];
        let first = hello::request(host,&shares)?;
        self.send(22,&first)?;
        let sh = self.next(2,true)?;
        let (suite,shared) = hello::selected(body(&sh)?,&shares)?;
        self.suite = suite;
        let h = hash(suite);
        let mut transcript = h.start();
        transcript.update(&first);
        transcript.update(&sh);
        let mut keys = Schedule::new(h,transcript,shared.bytes())?;
        self.tx = Some(Traffic::from_secret(suite,&keys.client)?);
        self.rx = Some(Traffic::from_secret(suite,&keys.server)?);
        let ee = self.next(8,false)?;
        hello::encrypted(body(&ee)?,host.parse::<IpAddr>().is_err())?;
        keys.transcript.update(&ee);
        let msg = self.next(11,false)?;
        let certs = chain(body(&msg)?)?;
        let leaf = verify.check(host,&certs)?;
        keys.transcript.update(&msg);
        let cv = self.next(15,false)?;
        let mut s = body(&cv)?;
        if !leaf.verify(word(&mut s)?,&keys.proof(),only(s,2)?) { return Err(DECRYPT); }
        keys.transcript.update(&cv);
        keys.check(&self.next(20,true)?,true)?;
        let (client,server) = keys.application(suite)?;
        self.rx = Some(server);
        self.send(22,&keys.finished(false)?)?;
        self.tx = Some(client);
        // Both supported certificate signature schemes use SHA-256 for
        // tls-server-end-point, independently of the negotiated cipher.
        self.endpoint = Some(crypto::sha256(certs.first().ok_or(BAD_CERT)?));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8448 section 3. Treat the RSA certificate and its signature as
    // opaque transcript bytes. The two Finished MACs cover the entire flight.
    const CLIENT: &str = "010000c00303cb34ecb1e78163ba1c38c6dacb196a6dffa21a8d9912ec18a2ef6283024dece7000006130113031302010000910000000b0009000006736572766572ff01000100000a00140012001d0017001800190100010101020103010400230000003300260024001d002099381de560e4bd43d23d8e435a7dbafeb3c06e51c13cae4d5413691e529aaf2c002b0003020304000d0020001e040305030603020308040805080604010501060102010402050206020202002d00020101001c00024001";
    const SERVER: &str = "020000560303a6af06a4121860dc5e6e60249cd34c95930c8ac5cb1434dac155772ed3e2692800130100002e00330024001d0020c9828876112095fe66762bdbf7c672e156d6cc253b833df1dd69b1b04e751f0f002b00020304";
    const FLIGHT: &str = "080000240022000a00140012001d00170018001901000101010201030104001c00024001000000000b0001b9000001b50001b0308201ac30820115a003020102020102300d06092a864886f70d01010b0500300e310c300a06035504031303727361301e170d3136303733303031323335395a170d3236303733303031323335395a300e310c300a0603550403130372736130819f300d06092a864886f70d010101050003818d0030818902818100b4bb498f8279303d980836399b36c6988c0c68de55e1bdb826d3901a2461eafd2de49a91d015abbc9a95137ace6c1af19eaa6af98c7ced43120998e187a80ee0ccb0524b1b018c3e0b63264d449a6d38e22a5fda430846748030530ef0461c8ca9d9efbfae8ea6d1d03e2bd193eff0ab9a8002c47428a6d35a8d88d79f7f1e3f0203010001a31a301830090603551d1304023000300b0603551d0f0404030205a0300d06092a864886f70d01010b05000381810085aad2a0e5b9276b908c65f73a7267170618a54c5f8a7b337d2df7a594365417f2eae8f8a58c8f8172f9319cf36b7fd6c55b80f21a03015156726096fd335e5e67f2dbf102702e608ccae6bec1fc63a42a99be5c3eb7107c3c54e9b9eb2bd5203b1c3b84e0a8b2f759409ba3eac9d91d402dcc0cc8f8961229ac9187b42b4de100000f000084080400805a747c5d88fa9bd2e55ab085a61015b7211f824cd484145ab3ff52f1fda8477b0b7abc90db78e2d33a5c141a078653fa6bef780c5ea248eeaaa785c4f394cab6d30bbe8d4859ee511f602957b15411ac027671459e46445c9ea58c181e818e95b8c3fb0bf3278409d3be152a3da5043e063dda65cdf5aea20d53dfacd42f74f3140000209b9b141d906337fbd2cbdce71df4deda4ab42c309572cb7fffee5454b78f0718";

    fn hex(s: &str) -> Vec<u8> {
        s.as_bytes().chunks_exact(2).filter_map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).ok()?,16).ok()
        }).collect()
    }

    fn trace() -> T<()> {
        let first = hex(CLIENT);
        let offer = hello::parse(body(&first)?,&[0x1301],hello::EC,false)?;
        assert!(offer.group == 29 && offer.name.as_deref() == Some("server"));
        let private = hex("b1580eeadf6dd589b8ef4f2d5652578cc810e9980191ec8d058308cea216a21e");
        let shared = crypto::x25519(&private,offer.key.ok_or(INVALID)?).ok_or(INVALID)?;
        let mut transcript = Hash::Sha256.start();
        transcript.update(&first);
        transcript.update(&hex(SERVER));
        let mut keys = Schedule::new(Hash::Sha256,transcript,shared.bytes())?;
        assert!(keys.client.bytes() == hex("b3eddb126e067f35a780b3abf45e2d8f3b1a950738f52e9600746a0e27a55a21"));
        assert!(keys.server.bytes() == hex("b67b7d690cc16c4e75e54213cb2d37b4e9c912bcded9105d42befd59d391ad38"));
        assert!(keys.master.bytes() == hex("18df06843d13a08bf2a449844c5f8a478001bc4d4c627984d5a41da8d0402919"));
        let flight = hex(FLIGHT);
        keys.transcript.update(flight.get(..621).ok_or(DECODE)?);
        assert!(keys.check(&[20,0,0,1,0],true) == Err(DECRYPT));
        keys.check(flight.get(621..).ok_or(DECODE)?,true)?;
        let (mut client,_) = keys.application(0x1301)?;
        let mut traffic = Traffic::from_secret(0x1301,&keys.client)?;
        let packet = hex("170303003575ec4dc238cce60b298044a71e219c56cc77b0517fe9b93c7a4bfc44d87f38f80338ac98fc46deb384bd1caeacab6867d726c40546");
        let mut data = packet.get(5..).ok_or(DECODE)?.to_vec();
        assert!(traffic.open(packet.get(..5).ok_or(DECODE)?,&mut data)? == 22);
        keys.check(&data,false)?;
        let packet = hex("1703030043a23f7054b62c94d0affafe8228ba55cbefacea42f914aa66bcab3f2b9819a8a5b46b395bd54a9a20441e2b62974e1f5a6292a2977014bd1e3deae63aeebb21694915e4");
        let mut data = packet.get(5..).ok_or(DECODE)?.to_vec();
        assert!(client.open(packet.get(..5).ok_or(DECODE)?,&mut data)? == 23);
        assert!(data == (0u8..50).collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn rfc8448() { assert!(trace() == Ok(())); }

    #[test]
    fn negotiated_messages() {
        let data = hex(CLIENT);
        let s = data.get(4..).unwrap_or_default();
        assert!(hello::parse(s,&SUITES,hello::EC,true).err() == Some(ALPN));
        assert!(hello::parse(s,&[],hello::EC,false).err() == Some(FAILURE));
        assert!(hello::parse(s,&SUITES,hello::ED,false).err() == Some(FAILURE));
        assert!(hello::encrypted(&[0,0],false).is_ok());
        assert!(hello::encrypted(&[0,4,0,0,0,0],false).is_err());
        assert!(chain(&[0,0,0,0]).is_err());
        assert!(extensions(&[0,8,0,1,0,0,0,1,0,0]).is_err());
        for i in 0..s.len() {
            assert!(hello::parse(s.get(..i).unwrap_or_default(),&SUITES,hello::EC,false).is_err());
        }
    }

    fn random(seed: &mut u32) -> u32 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *seed
    }

    #[test]
    fn mutated_handshakes_and_records() {
        let seed = hex(CLIENT);
        let mut state = 7721u32;
        for i in 0..100000 {
            let mut data = seed.clone();
            if i % 2 == 0 {
                data.resize(random(&mut state) as usize % 512,0);
                for b in &mut data { *b = (random(&mut state) >> 24) as u8; }
            } else {
                for _ in 0..(i % 7 + 1) {
                    let pos = random(&mut state) as usize % seed.len();
                    if let Some(b) = data.get_mut(pos) { *b ^= (random(&mut state) >> 24) as u8; }
                }
            }
            let s = data.get(4..).unwrap_or_default();
            let _ = hello::parse(s,&SUITES,hello::EC,false);
            let _ = hello::selected(s,&[]);
            let _ = chain(s);
            let _ = hello::encrypted(s,true);
            if let Some(&[kind,_,_,hi,lo]) = data.get(..5) {
                let _ = size(kind,u16::from_be_bytes([hi,lo]),i % 3 == 0);
            }
        }
    }
}
