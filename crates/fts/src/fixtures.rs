//! 4523 words and what PostgreSQL 17's `english_stem` makes of each, recorded with `ts_lexize`.
//! `word` alone is its own stem, `word:stem` isn't, and `word!` is a stop word. In parts, as
//! one string this long has no proof.

pub const STEMS: [&str; 11] = [
r"
''tis:'tis aabbcc abandoned:abandon abandoning:abandon abbreviated:abbrevi abca abcable:abcabl abcancy:abcanc abcator:abcat abcy:abci ablealiti:ableal
ableed:able ableement ableentli:ableent ables:abl abli aborting:abort about! above! abs:ab absorbed:absorb acceptance:accept acceptor accessed:access
accidental:accident according:accord account accountedable:accounted accountedality:accounted accountedational:accounted accountedized:accounted
accountedousli:accounted accounts:account accumulate:accumul acknowledged:acknowledg acknowledgements:acknowledg acknowledges:acknowledg
acknowledging:acknowledg acknowledgments:acknowledg aclexplode:aclexplod aclitemout acos:aco acquires:acquir acquisition:acquisit actions:action
active:activ actual actually:actual adaiveness:adaiv adaly:adali adaous adaousli:adaous adc adcable:adcabl adcancy:adcanc adcingly:adc additions:addit
additiveability:additiv additiveanci:additiv additiveedly:additive additiveent:additiv additiveies:additivei addressed:address addsalize:addsal
addsator:addsat adequate:adequ adjusts:adjust administration:administr admission:admiss admit adoptsable:adopts adoptsicate:adopts adoptsiciti:adopts
adoptsing:adopts adoptsiviti:adopts adoptsization:adopts adrator:adrat adrency:adrenc adricity:adric adrion advances:advanc advancing:advanc
advertise:advertis advertised:advertis advertising:advertis affect affects:affect after! again! ageator:ageat ageedly:age ageful:age ageiveness:ageiv
agent ages:age agg agginitval:agginitv aggmfinalmodify:aggmfinalmodifi aggminitval:aggminitv aggnumdirectargs:aggnumdirectarg
aggtransspace:aggtransspac aggtranstype:aggtranstyp agreed:agre agreement ahead al alert alertaliti:alert alertative:alert alertbli:alertbl
alertizing:alert alerts:alert algorithm aliased:alias aliasedability:aliased aliasedanci:aliased aliaseded:aliased aliasedible:aliased
aliasedy:aliasedi aligned:align alike:alik alikeative:alik alikeiviti:alik alitiate:aliti alitiful:aliti alitiism:aliti alive:aliv all!
allballs:allbal allocated:alloc allocations:alloc allow allowance:allow allows:allow alongside's:alongsid alongsidealiti:alongsid
alongsideentli:alongsid alongsideicity:alongsid alongsidement:alongsid alongsideness:alongsid alpine:alpin alpneed:alpne alpnement alpnization:alpniz
alpnly:alpn alternate:altern always:alway alwaysational:always alwaysed:always alwaysenci:always alwaysical:always alwaysly:alwaysli alwaysness:always
am! ambiguity:ambigu ambiguous:ambigu amhandler:amhandl amhandler's:amhandl amhandlerenci:amhandler amhandlerer:amhandler amhandlericate:amhandler
amhandlerive:amhandler amopfamily:amopfamili amoplefttype:amoplefttyp amopopr amoppurpose:amoppurpos amoprighttype:amoprighttyp amprocnum amtype:amtyp
anadyr analyse:analys analysealism:analys analysealiti:analys analysebli:analysebl analyseentli:analys analyseized:analys analyseness:analys
analysis:analysi analytics:analyt analyze:analyz analyzed:analyz analyzing:analyz ancestry:ancestri anchors:anchor anchorsency:anchors
anchorsfulli:anchors anchorsizing:anchors and! andes anew angles:angl announce:announc announced:announc announces:announc answerancy:answer
answerational:answer answerbli:answerbl answeribility:answer answeriviti:answer answerogy:answerogi antarctica anthropics:anthrop any! anyarray
anybodyabli:anybody anybodyational:anybody anybodyeedly:anybodye anybodyment:anybody anycompatible:anycompat
anycompatiblemultirange:anycompatiblemultirang anycompatiblerange:anycompatiblerang anyone's:anyon anyoneence:anyon anyoneible:anyon anyoneizer:anyon
anyonement:anyon anyrange:anyrang anything:anyth anyway apacheed:apache apacheentli:apach apacheied:apachei apacheization:apach apostrophe:apostroph
app appear appearsalize:appears appearses:appears appearsizing:appears appended:append appending:append applications:applic apply:appli
applyentli:applyent applyingism:applying applyingizing:applying applyinglessli:applyingless applyingment:applying applyiveness:applyiv
applyogy:applyogi applyousli:applyous approval:approv approximate:approxim approximated:approxim approximately:approxim approximation:approxim
arbiters:arbit arbitrarily:arbitrarili arbitrary:arbitrari arbitrate:arbitr arcanci:arcanc arcent archived:archiv archiver:archiv archives:archiv
archivesed:archives archivesfulli:archives archivesiciti:archives archivess archivess':archivess arcied:arci arcingly:arc arcizer:arciz args:arg
argument arguments:argument argv arithmetic:arithmet arm arms:arm arnoffant:arnoff arnoffedly:arnof arnoffent:arnoff arnoffizer:arnoff
arnoffly:arnoffli arrange:arrang arrive:arriv arriveate:arriv arrived:arriv arriveentli:arriv arriveies:arrivei arriveing:arriv arrively:arriv
arrives:arriv arsenal arsenic asensitive:asensit aside:asid asind asked:ask asking:ask asks:ask asksabli:asksabl askseed:askse asksous
assertions:assert assignalism:assign assignant:assign assignate:assign assigned:assign assignfulness:assign assigns:assign astraable:astraabl
astraalism:astraal astraful:astra astraive:astraiv asuncion asymmetric:asymmetr atanabli:atan atand atanic:atan ataning:atan atanogy:atanogi
atchesant:atches atchesible:atches atchesism:atches atchesized:atches atchess':atchess ation ational's:ation ationalable:ational ationalance:ational
ationalicate:ational ationalism:ation ationalized:ation ative:ativ atlas atomic:atom atomically:atom atomsedly:atoms atomseedly:atomse atomsic:atoms
atomsiciti:atoms atomsogy:atomsogi attach attacks:attack attcollation:attcol attcompression:attcompress attempts:attempt attgenerated:attgener
atthasmissing:atthasmiss attisdropped:attisdrop attname:attnam attribute:attribut atttypidaliti:atttypid atttypidant:atttypid atttypidies:atttypidi
atttypids:atttypid atttypids':atttypid audits:audit authenticated:authent authenticates:authent authoritative:authorit authorization:author
authorize:author automatic:automat available:avail average:averag averaged:averag averages:averag averagesabli:averages averagesanci:averages
averagesative:averages averagesful:averages awaiting:await awaits:await away axes:axe axis:axi ay backed:back backends:backend backendsabli:backends
backendsal:backends backendseed:backendse backendser:backends backendsibility:backends backendsing:backends backpressure:backpressur
backtrace:backtrac backtracking:backtrack backup backups:backup bad balance:balanc banner baseline:baselin batched:batch bc bcat bcd because!
become:becom becomes:becom been! before! behave:behav behind being! below! beneath beside:besid besidesant:besides besidesize:besides
besidesness:besides bias bid binaries:binari binary:binari bindings:bind binds:bind bitand bitcode:bitcod biteedly:bite bitfulli:bit bitlength
bitwise:bitwis bity:biti biws:biw blah blinded:blind blocking:block blocks:block blowfish body:bodi book bookkeeping:bookkeep books:book bool
booleanal:boolean booleananci:boolean booleanent:boolean booleaner:boolean booleans:boolean boolies:booli boolin boolize:booliz boolness:bool
bools':bool bootable:bootabl booting:boot borrowative:borrow borrowful:borrow borrowic:borrow borrowied:borrowi borrowies:borrowi borrowism:borrow
",
r"
both! boundaries:boundari boundary:boundari bounded:bound bounding:bound boundsbli:boundsbl boundsfulli:bounds boundsism boundsizing:boundsiz
boxed:box boxes:box boy's:boy branch branches:branch branching:branch breakers:breaker breaks:break bridge:bridg brings:bring brokenalize:broken
brokenible:broken brokeningly:broken brokenizer:broken brokenlessli:brokenless brown bt btequalimage:btequalimag btrimability:btrimabl
btrimalism:btrimal btrimbli:btrimbl btrimement btvarstrequalimage:btvarstrequalimag bucket bucketanci:bucket bucketedalism:bucketed
bucketedance:bucketed bucketedator:bucketed bucketedence:bucketed bucketedor bucketes:bucket bucketful:bucket bucketive:bucket buckets:bucket
buffered:buffer buffering:buffer builder builders:builder builders's:builder buildersability:builders buildersabli:builders buildersies:buildersi
buildersized:builders buildersizing:builders builtins:builtin bump bumped:bump bumpibility:bumpibl bumpicate:bumpic bundle:bundl bundled:bundl by!
bypass byteaposance:byteapos byteaposative:byteapos byteaposic:byteapos byteaposingly:byteapos byteaposlessli:byteaposless cache:cach cached:cach
caching:cach cafabli:cafabl cafeed:cafe cafent caficiti:cafic caficity:cafic cafized:cafiz cahillies:cahilli cahillogy:cahillog cahillous:cahil
cahillousli:cahil calculation:calcul calculations:calcul callalism:callal callback callbacks:callback calleedly:calle caller callers:caller
callibility:callibl callive:calliv can! cancel canceling:cancel cancellable:cancel cancellations:cancel cancelled:cancel cancels:cancel
candidate:candid canning capability:capabl capable:capabl capacity:capac captured:captur captures:captur cardinality:cardin carlisle:carlisl
carriage:carriag carry:carri carryator:carryat carryible:carryibl carrying:carri cartesianabli:cartesian cartesianalism:cartesian
cartesianency:cartesian cartesians:cartesian cartesians':cartesian cases:case cast casts:cast castsource:castsourc catability:catabl catalism:catal
catalogs:catalog catative:catat catches:catch cated:cate category:categori cause:caus causes:caus cbrtiveness:cbrtive cbrts ceiling:ceil cells:cell
cents:cent century:centuri certainly:certain certificate:certif certificates:certif cfgeedly:cfgeed cfgparser cfgy:cfgi chagos:chago chained:chain
chaining:chain chains:chain challenge:challeng chance:chanc changes:chang channels:channel charged:charg charges:charg charin charout
charoutative:charout charoutingly:charout charoutization:charout charoutized:charout cheaper checkable:checkabl checked:check checker
checkeraliti:checker checkerant:checker checkered:checker checkerical:checker checks:check checksum checksummed:checksum childeedly:childe
childence:childenc childes:child childiviti:childiv childrenality:children childrenancy:children childrenentli:children childreningly:children
childrenlessli:childrenless choices:choic choose:choos choosealize:chooseal chooseentli:chooseent chooseingly:choos chosen cidin cidr circle:circl
circleation:circleat circlebli:circlebl circleenci:circleenc circleingly:circl citextin citextout civil claimed:claim claiming:claim claims:claim
clamped:clamp clamping:clamp classes:class classifier:classifi classoidal:classoid classoidation:classoid classoidedly:classoid classoideed:classoide
classoides:classoid classoidousli:classoid cleartext clientcert clip clmul clocks:clock cloned:clone clonesability:clones clonesable:clones
clonesative:clones clonesible:clones clonesizer:clones clonesment:clones cloning:clone close closed:close closes:close closing:close closure:closur
clr clredly:clred clrsing clrsly:clrsli clustering:cluster cminanci:cminanc cminative:cminat cminizer:cminiz cminogy:cminogi cminousness:cminous
coarse:coars codebase:codebas codesancy:codes codeseed:codese codeses:codes codesible:codes codesize:codes codesized:codes codex coerce:coerc
coerced:coerc coerces:coerc coercingabli:coercing coercingance:coercing coercingement:coercing coercingence:coercing coercingible:coercing
coercingic:coercing coincide:coincid col collapsed:collaps collation:collat collationedly:collat collationiciti:collation collationicity:collation
collationization:collation collationor collcollate:collcol collctypeation:collctyp collctypeement:collctyp collctypeiciti:collctyp
collctypeogy:collctypeogi collctypey collect collected:collect collencoding:collencod collicurules:collicurul colliding:collid collname:collnam
collprovider:collprovid combination:combin combine:combin combinedate:combined combinedative:combined combinedfulli:combined combines:combin command
commands:command commandsful:commands commandsic:commands commandsive:commands commandsousness:commands commandss commentality:comment
commentible:comment commenticity:comment commentogi comments:comment committing:commit commun commune communicates:communic communication:communic
communing:commune communingly:commune communism community:communiti communive:communiv communization:communiz communy:communi commutative:commut
commutator:commut commute:commut commuted:commut compaction:compact companion comparable:compar compare:compar compareable:compar comparealize:compar
compareency:compar comparison comparisons:comparison compatibility:compat compensate:compens compensation:compens competed:compet competing:compet
compile:compil compiled:compil compiler:compil complete:complet completed:complet completes:complet completion:complet components:compon
composite:composit compositeability:composit compositealize:composit compositeent:composit compositeible:composit compositeizer:composit
compositeogy:compositeogi composites:composit compress compresses:compress compression:compress compute:comput computed:comput concatenates:concaten
concatenation:concaten concatenations:concaten concrete:concret concurrency:concurr cond condeferrable:condeferr condeferred:condef conds:cond
confdeltype:confdeltyp confidently:confid configurable:configur configuration:configur configurations:configur configured:configur confined:confin
confirmed:confirm confirmedancy:confirmed confirmedant:confirmed confirmedate:confirmed confirmededly:confirmed confirmedousli:confirmed
conflated:conflat conflict conflictement:conflict conflicter:conflict conflictied:conflicti conflictingly:conflict conflictize:conflict
conflicts:conflict conflictsfulness:conflicts conflictsingly:conflicts conflictsiviti:conflicts conforencoding:conforencod confrelid conindid
conjunctative:conjunct conjunctency:conjunct conjunctization:conjunct conjunctor conkey connameent:connam connameibility:connam connameive:connam
connameization:connam connamey connection:connect conninfoal:conninfo conninfoaliti:conninfo conninfoational:conninfo conninfoer:conninfo
conninfoness:conninfo conninfos':conninfo conowner:conown conparentid consecutive:consecut consequence:consequ consequences:consequ
conservative:conserv conservatively:conserv consistent:consist consists:consist const constraints:constraint constructing:construct
construction:construct consulted:consult consume:consum consumer:consum consumeralism:consumer consumerency:consumer consumerent:consumer
",
r"
consumerful:consum consumerogy:consumerogi consumes:consum consuming:consum contained:contain container:contain containment:contain contention:content
contents:content context contexts:context contiguous:contigu continuation:continu continues:continu continuously:continu control controlled:control
controls:control contype:contyp convenience:conveni convention:convent converge:converg conversions:convers converting:convert converts:convert
convertsational:converts convertseedly:convertse convertsiviti:converts convertsment:converts coordinates:coordin copies:copi corrected:correct
correcting:correct corrections:correct correlated:correl correlation:correl corresponding:correspond corrupt corruption:corrupt cos cosd cosh cosmos
counted:count coupled:coupl coupling:coupl coverageanci:coverag coverageative:coverag coverageenci:coverag coverageicity:coverag covering:cover cr
crasheseedly:crashese crashesement:crashes crashesicate:crashes crashesicity:crashes create:creat createalism:createal createes:create
createogy:createogi createor createrole:createrol creates:creat cried:cri cries:cri criterion critical:critic crosses:cross crypt crypto
cryptographic:cryptograph ct ctoration:ctorat ctorful:ctor ctoricity:ctoric ctoried:ctori ctorive:ctoriv curated:curat curly:cur
currentlyality:currently currentlyational:currently currentlyiciti:currently currentlyingly:current cursors:cursor curves:curv customized:custom
damaged:damag dangling:dangl dat databases:databas datacl datagrams:datagram datatypes:datatyp datatypesation:datatypes datatypesicate:datatypes
datatypesies:datatypesi datatypesousli:datatypes datatypesy:datatypesi daterange:daterang dates:date daticurules:daticurul datid
datistemplate:datistempl datlocaleability:datlocal datlocaleation:datlocal datlocalement:datlocal datlocaleousli:datlocal datlocprovider:datlocprovid
dattablespace:dattablespac davis:davi days:day dbidalism:dbidal dbidance:dbidanc dbidenci:dbidenc dbidic dbnameation:dbnameat dbnameational:dbnameat
dbnameing:dbname dbnameli:dbname dbnameous dc ddl deadline:deadlin deadlocks:deadlock dealloc dearmor debug december:decemb decided:decid
decisions:decis declarations:declar declare:declar declared:declar declares:declar declassify:declassifi decline:declin decode:decod decoded:decod
decoder:decod decoding:decod decrease:decreas dedicated:dedic deep deeply:deepli defaclaclalism:defaclacl defaclaclative:defaclacl
defaclacles:defaclacl defaclaclful:defaclacl defaclaclization:defaclacl defaclnamespace:defaclnamespac defaclobjtype:defaclobjtyp defaclrole:defaclrol
defaultibility:default defaultingly:default defaultly:default defaultment:default defaults:default deferrable:deferr deferred:defer defers:defer
defined:defin definer:defin defines:defin deforming:deform defs:def deletes:delet deliberate:deliber deliver:deliv delivered:deliv delivering:deliv
delivers:deliv demo denialsancy:denials denialsate:denials denialser:denials denialsible:denials denialsicate:denials denotes:denot denoting:denot
dense:dens denselyalism:densely denselyed:dens denselyible:densely denselyic:densely denselyous:densely deparsing:depars dependencies:depend
dependents:depend depending:depend depends:depend depper deps:dep deptype:deptyp der dereferenced:dereferenc derive:deriv derives:deriv
derivesator:derives derivesbli:derivesbl deriveser:derives derivesizer:derives descendants:descend descending:descend describe:describ
describes:describ describing:describ description:descript descriptions:descript desired:desir destination:destin details:detail detected:detect
determine:determin determined:determin deterministic:determinist detoasted:detoast developer:develop deviation:deviat device:devic dexp
diagnostic:diagnost diagonal:diagon dictionaries:dictionari dictionary:dictionari dictnamespace:dictnamespac dictowner:dictown dictownerancy:dictowner
dictownerate:dictowner dictowneredly:dictown dictownereedly:dictownere dictownerer:dictowner dictownerizer:dictowner did! dies:die diff
differences:differ different:differ differentiator:differenti differentiators:differenti digit digital:digit digits:digit dimension:dimens
dimensions:dimens dims:dim directed:direct directly:direct directlyality:directly directlyed:direct directlyent:directly directlyization:directly
directlyize:directly directories:directori dirtied:dirti dirties:dirti dirty:dirti disable:disabl disabled:disabl disables:disabl disagree:disagre
disagrees:disagre disallowbli:disallowbl disallowed:disallow disallowies:disallowi disallowization:disallow disappear disappears:disappear
disaster:disast discarded:discard discarding:discard discipline:disciplin disconnection:disconnect disconnects:disconnect discovered:discov
discovery:discoveri discoveryful:discovery discoveryiciti:discovery discoveryied:discoveryi discoveryized:discovery discriminants:discrimin
disjunction:disjunct dispersion:dispers displacement:displac displayedible:displayed displayedies:displayedi displayediviti:displayed
displayedize:displayed displaying:display displays:display distances:distanc distinctability:distinct distinctality:distinct distinctalize:distinct
distinctbli:distinctbl distinctli:distinct distinguish distinguishable:distinguish div diverged:diverg divides:divid divisor dm dockerfile:dockerfil
docs:doc docsenci:docsenc docsive:docsiv document does! doing! domain domains:domain don! dooms:doom dotation:dotat dotence:dotenc dotent
dotfulness:dot doticate:dotic dotousness:dotous dotted:dot double:doubl downward drained:drain draw draws:draw drive driven driveraliti:driver
driverality:driver driverative:driver driveringly:driver driverly:driver driverousli:driver drivers:driver drives:drive dropdb dropped:drop
droppingable:dropping droppingational:dropping droppingeedly:droppinge droppingli:dropping drops:drop dround dst dstancy:dstanci dstizing:dstize due
dumpance:dumpanc dumpeed:dumpe dumpiviti:dumpiv dumpogi duplicates:duplic dups:dup durability:durabl durable:durabl durably:durabl durations:durat
during! dx dying:die dyingedly:dying dyingentli:dyingent dyingfulness:dying dyingible:dyingibl dyingizer:dyingiz dyingousness:dyingous
dynamically:dynam each! earlialism:earlial earlied:ear earliic earliied:earlii early:earli earring east ecdh ecdhement ecdhment ecdsa edit editor
edits:edit edly:ed edwards:edward edwardsant:edwards edwardsiviti:edwards edwardsization:edwards edwardsogi eedlyeed:eedlye eedlying:eed
eedlyize:eedlyiz effective:effect efficient:effici efficiently:effici elects:elect element elides:elid else:els elseif embedded:embed emitted:emit
emptyator:emptyat emptyed:empti emptyedly:empti emptyer emptyiveness:emptyiv enabled:enabl enables:enabl enclose:enclos encloseative:enclos
encloseicity:enclos encloseizer:enclos encloseness:enclos encoded:encod encoder:encod encodes:encod encoding:encod encodings:encod encrypt
encrypted:encrypt encryption:encrypt end endable:endabl endence:endenc endentli:endent endical:endic ending:end endingly:end enforce:enforc
enforcealiti:enforc enforceanci:enforc enforceentli:enforc enforceiveness:enforc enforceogy:enforceogi engine:engin engines:engin english
",
r"
enjoyed:enjoy enough ensure:ensur ensures:ensur ensuring:ensur enter entered:enter enters:enter entire:entir entirely:entir entity:entiti
entriesate:entries entriesentli:entries entrieses:entries entriesicate:entries entriesize:entries entriesness:entries enumtypid env envelope:envelop
environment:environ envoyedly:envoy envoyent:envoy envoyibility:envoy envoyment:envoy envoys':envoy eof ephemeral:ephemer equality:equal equals:equal
equateses:equates equatesical:equates equatesive:equates equatesizer:equates equatesness:equates equation:equat equence:equenc erase:eras
erasure:erasur erfcational:erfcat erfciciti:erfcic erfcive:erfciv errcode:errcod error errors:error errs:err escaped:escap escapes:escap
escapesative:escapes escapeseed:escapese escapesousli:escapes escaping:escap escapingation:escaping escapingator:escaping escapingence:escaping
escapingic:escaping escapingingly:escaping especially:especi establish established:establish estimate:estim estimates:estim european evaluated:evalu
evaluates:evalu evaluatesement:evaluates evaluatesizing:evaluates evaluatesous:evaluates evaluating:evalu evaluation:evalu everyone:everyon
everything:everyth everywhere:everywher evicted:evict eviction:evict evidence:evid evtenabled:evten evtevent:evtev evtowner:evtown evttags:evttag
exactly:exact examine:examin examples:exampl exceed except exceptions:except exchange:exchang exchanges:exchang exclality:exclal exclamation:exclam
excler excliveness:excliv exclude:exclud excluded:exclud exec execute:execut executed:execut executes:execut executing:execut exempts:exempt
existed:exist existing:exist exists:exist exit expanded:expand expanding:expand expansions:expans expected:expect expects:expect
experimental:experiment expiryed:expiri expiryent:expiry expiryible:expiry expiryization:expiry expiryizer:expiry explodeable:explod
explodeator:explod explodefulness:explod explodement:explod explodeogy:explodeogi exponents:expon export export's:export exportant:export
exporticity:export exportied:exporti exportingly:export exportli:export expose:expos exposed:expos exposedant:exposed exposedative:exposed
exposeded:exposed exposedeed:exposede exposediviti:exposed exposing:expos exposure:exposur exprate:exprat exprent expression:express
expressions:express expricity:expric exprion exprism exprs:expr extended:extend extension:extens extensions:extens extensive:extens extents:extent
exterior extname:extnam extnamespace:extnamespac extowner:extown extra extracts:extract extras:extra extrelocatable:extrelocat extrema
extversion:extvers facilitate:facilit factorial:factori fails:fail fair fallable:fallabl fallback's:fallback fallbacked:fallback
fallbackeedly:fallbacke fallbacker:fallback falles:fall fallfulli:fall fallible:fallibl falling:fall fallingal:falling fallingate:falling
fallingic:falling fallingism:falling falliveness:falliv fallment fallousness:fallous falls:fall fals:fal families:famili far's:far farance:faranc
farative:farat fast fastest fd fdatasyncalize:fdatasync fdatasyncancy:fdatasync fdatasyncfulness:fdatasync fdatasyncous:fdatasync fdff's:fdff
fdffible:fdffibl fdffies:fdffi fdwhandler feature:featur features:featur feed feffies:feffi feffized:feffiz feffousli:feffous feffs:feff fekete:feket
fenced:fenc fencing:fenc fetch fetched:fetch fetchedable:fetched fetchedalism:fetched fetchedeedly:fetchede fetchediveness:fetched fetchedizer:fetched
fetchedizing:fetched fewest ff fffdacbb ffff fi figuresant:figures figuresenci:figures figuresentli:figures figuresism:figures figuresy:figuresi file
filename:filenam filenames:filenam filing:file fillerence:filler fillericiti:filler fillerization:filler fillingative:filling fillingize:filling
fillingized:filling fillingizer:filling fillingly:fill fills:fill filters:filter finished:finish finite:finit firesical:fires firesive:fires
firesly:firesli firesousli:fires fixing:fix fixture:fixtur fixtureable:fixtur fixtureent:fixtur fizzed:fizz flag flagged:flag flags:flag flatten
flattenedalize:flattened flattenedance:flattened flattenedational:flattened flattenedentli:flattened flattenedful:flattened flattenedor
flattening:flatten floating:float floats:float flooring:floor flow flushed:flush flushentli:flushent flushies:flushi flushing:flush flushy:flushi fo
folders:folder follow followability:follow followbli:followbl followlessli:followless followly:followli follows':follow followsalism:follows
followsalize:follows followsentli:follows followsicate:follows followsly:followsli followss':followss for! forbids:forbid forcedant:forced
forcedative:forced forcedicate:forced forcedied:forcedi forceds':forc forces:forc forgets:forget forked:fork forks:fork formalabli:formal
formaler:formal formalize:formal formalli:formal formalousness:formal formals':formal formatted:format formatter:formatt formatteralize:formatter
formatterative:formatt formatteribility:formatter formatterization:formatter formed:form forms:form formulas:formula forwarded:forward
forwarding:forward foxal foxance:foxanc foxingly:fox foxize:foxiz foxizer:foxiz fractions:fraction frame framing:frame freedom freezeanci:freezeanc
freezeful:freez freezeical:freezeic freezeies:freezei freezeogy:freezeogi freezes:freez freqs:freq freqsalism:freqsal freqsfulli:freqs
freqsicity:freqsic freqsogy:freqsogi freqsousness:freqsous freshly:fresh from! frontal frontanci:frontanc fronticate:frontic frontiveness:frontiv
frontli:front ft ftoptionsancy:ftoptions ftoptionsative:ftoptions ftoptionsibility:ftoptions ftoptionsic:ftoptions funcs:func functionability:function
functionally:function functionent:function functionentli:function functionibility:function functions:function fuzzy:fuzzi fzero gained:gain
gainsalism:gainsal gainsency:gainsenc gaps:gap garbage:garbag gate gathersement:gathers gathersent:gathers gathersicity:gathers gathersogy:gathersogi
gathersous:gathers gcd general generate:generat generating:generat generation:generat generic gentlality:gentlal gentliciti:gentlic gentliviti:gentliv
gently:gentl geomean geometric:geometr geometric's:geometr geometricate:geometr geometriciveness:geometric geometriclessli:geometricless
geometricousness:geometric getting:get ginarrayconsistent:ginarrayconsist ginarraytriconsistent:ginarraytriconsist ginhandler:ginhandl github
gives:give giving:give global gmt goal goals:goal goods:good grade granted:grant grantee:grante grantors:grantor grantorsalize:grantors
grantorsence:grantors grantorsfulli:grantors grantorsiviti:grantors grants:grant greatest greedy:greedi greenwich greeting:greet gregorian
gridability:gridabl gridalize:gridal gridism gridive:gridiv gridiveness:gridiv gridness:grid group grows:grow gtsvectorbli:gtsvectorbl
gtsvectorement:gtsvector gtsvectorfulness:gtsvector gtsvectoricate:gtsvector gtsvectorized:gtsvector guarantee:guarante guaranteed:guarante
guards:guard guidance:guidanc guide:guid gular gumentbli:gumentbl gumenteedly:gumente gumentence:gument gumentogy:gumentogi gy ha had! halving:halv
handleate:handleat handled:handl handleiciti:handleic handleingly:handl handleizer:handleiz handoffality:handoff handoffance:handoff
",
r"
handoffent:handoff handoffing:handof handoffizer:handoff happensent:happens happenses:happens happensic:happens happensingly:happens hard harness:har
harnesses:har has! hashbpchar hashcharextended:hashcharextend hashed:hash hashenumextended:hashenumextend hashhandler:hashhandl hashinet hashing:hash
hashmacaddrextended:hashmacaddrextend hashtextextended:hashtextextend hashvarlenaextended:hashvarlenaextend hasindexes:hasindex hastriggers:hastrigg
having! hdral hdrate hdrency:hdrenci hdrfulli hdrli he! headers:header headlineability:headlin headlineal:headlin headlineate:headlin
headlineedly:headline headlineize:headlin heap hemispheres:hemispher herring herselfalize:herself herselfancy:herself herselfative:herself
herselfence:herself hh hhh hide higheres:higher higherfulness:higher higherly:higher higherous:higher highers':higher highest highical:highic
highicity:highic highlightall:highlightal highment highousli:highous himself! hints:hint hissing:hiss histograms:histogram historical:histor
history's:histori historyed:histori historyible:history historyic:history historyiviti:history hitalism:hital hitalize:hital hitance:hitanc
hiticity:hitic hitingly:hite hitsable:hitsabl hitsance:hitsanc hitsousness:hitsous hitss':hitss hms holdable:holdabl holding:hold honour hoped:hope
hoping:hope hopped:hop hostname:hostnam hostsslable:hostsslabl hostssled:hostssl hostsslency:hostsslenc hour howe howeance:howeanc howeation:howeat
howeence:howeenc howeing:how however:howev hv hyphenated:hyphen hyphens:hyphen hypothetical:hypothet hz icate:icat idempotent:idempot
identically:ident identifiers:identifi identify:identifi identities:ident idl idly:idl idx ie if! iff ignore:ignor image:imag immediate:immedi
immediately:immedi impl implementation:implement implementations:implement implemented:implement implementing:implement implicitly:implicit
imply:impli inc incarnation:incarn included:includ inclusion:inclus inclusionalize:inclusion inclusionence:inclusion inclusionibility:inclusion
inclusionment:inclusion inclusionousli:inclusion incoming:incom incomingal:incoming incomingator:incoming incomingingly:incoming increaseeed:increasee
increaseies:increasei increaseiviti:increas increment increments:increment indcollation:indcol indefinite:indefinit indents:indent
independently:independ indexes:index indexname:indexnam indexnameate:indexnam indexnameous:indexnam indexnameousli:indexnam indexprs:indexpr
indicates:indic indication:indic indicative:indic indices:indic indicesal:indices indicesied:indicesi indicesingly:indices indicesousli:indices
indisexclusion:indisexclus indislive:indisl indisready:indisreadi indisreplident:indisreplid individuals:individu indnkeyatts:indnkeyatt
indoptionaliti:indopt indoptionement:indoption indoptionibility:indoption indoptioniviti:indoption indoptionment:indoption indpred:indpr indrelid
infer inference:infer infrastructure:infrastructur inhdetachpending:inhdetachpend inheritance:inherit inherits:inherit inhparent:inhpar
initialize:initi initially:initi initprivsability:initprivs initprivsabli:initprivs initprivsive:initprivs initprivsiviti:initprivs
initprivsousness:initprivs injection:inject inning inputs:input insensitive:insensit insensitively:insensit insert inserter:insert insertion:insert
inserttrue:inserttru inside:insid installation:instal installs:instal instance:instanc instants:instant instruction:instruct integrate:integr
integrated:integr intenteed:intente intentfulness:intent intenticate:intent intentive:intent intentization:intent intentousness:intent inter
interfaces:interfac internal:intern internally:intern internet interoperability:interoper interpolated:interpol interpretation:interpret
interpreter:interpret interpreting:interpret intersect intersection:intersect interval:interv intricate:intric intype:intyp inv invalidated:invalid
invariants:invari inverses:invers investigate:investig invisible's:invis invisibleate:invisibl invisibleation:invisibl invisibleibility:invisibl
invisibleicity:invisibl invocation:invoc invoice:invoic invoked:invok invoked's:invok invokedative:invoked invokeded:invoked invokedes:invoked
invoker:invok invokeranci:invoker invokerate:invoker invokerenci:invoker invokerible:invoker invokerization:invoker invokeror invokes:invok
invoking:invok io irrelevant:irrelev isempty:isempti isnull:isnul isolation:isol isstdalize:isstdal isstdbli:isstdbl isstdence:isstdenc
isstdied:isstdi isstdization:isstdiz issue:issu issuing:issu isut items:item iter iterate:iter iterative:iter iterator:iter ix ization:izat jacobian
jdbc jefe jn joinable:joinabl joiners:joiner joining:join joint jsonbality:jsonbal jsonbenci:jsonbenc jsonbiciti:jsonbic jsonbingly:jsonb jsonbion
judge:judg judgedalize:judged judgedative:judged judgedbli:judgedbl judgedicity:judged judgedied:judgedi judgement julian julyability:julyabl
julyable:julyabl julyicity:julyic julyive:julyiv junable:junabl junalism:junal junality:junal junanci:junanc junfulness:jun junousli:junous
justify:justifi karatsuba keeping:keep keeps:keep kept kernels:kernel keyed:key keys:key keytypebli:keytypebl keytypeed:keytype keytypefulness:keytyp
keytypeogy:keytypeogi keytypeousli:keytyp keyword keywords:keyword killalism:killal killed:kill killiciti:killic killicity:killic killization:killiz
killy:killi kilobyte:kilobyt kilobytes:kilobyt kilobytes's:kilobyt kilobytesedly:kilobytes kilobytesible:kilobytes kilobytesment:kilobytes km kraitd
kraitdable:kraitdabl kraitdabli:kraitdabl kraitdbational:kraitdbat kraitdbbli:kraitdbbl kraitdbing:kraitdb kraitdbingly:kraitdb kraitdbness:kraitdb
kraitdied:kraitdi kraitdiveness:kraitdiv kraitdor labelledabli:labelled labelledentli:labelled labelledism:labelled labelledize:labelled
labelledizing:labelled labels:label lack lackedability:lacked lackedibility:lacked lackeding:lacked lacks:lack ladies:ladi lanacl land lands:land
lanes:lane language:languag languagesancy:languages languagesation:languages languagesiviti:languages languagesization:languages languagess
laninline:laninlin lanowner:lanown lanpltrusted:lanpltrust lanvalidator:lanvalid large:larg larger largeralize:larger largericiti:larger
largerize:larger largerness:larger largerogi last lastfulness:last lastive:lastiv lastly:last lastness:last lastousness:lastous lasts:last
latches:latch latest launched:launch lawrence:lawrenc lax lay layer layers:layer layouts:layout leading:lead leak leaked:leak leap leaping:leap
leapiveness:leapiv lease:leas leave:leav leavingalism:leaving leavingational:leaving leavingbli:leavingbl leavingic:leaving leavingies:leavingi
leavingor ledger legacy:legaci lends:lend length lengths:length leveled:level levelededly:leveled leveledent:leveled leveledies:leveledi
leveledizing:leveled leveledousness:leveled lex lexed:lex lexeme:lexem lexeranci:lexer lexerate:lexer lexerive:lexer lexerizing:lexer libabli:libabl
libc libeed:libe libent libpqative:libpqat libpqes:libpq libpqiciti:libpqic library:librari license:licens lies:lie lifetime:lifetim
lifetimes's:lifetim lifetimesance:lifetimes lifetimesate:lifetimes lifetimesism:lifetimes lifetimesizing:lifetimes likely:like limb limbs:limb
",
r"
limitations:limit limits:limit line lines:line link linkability:linkabl linkation:linkat linkizing:linkiz linkousness:linkous links':link listed:list
listened:listen listeners:listen listening:listen listens:listen listens's:listen listensaliti:listens listensalize:listens listensedly:listens
listensizing:listens lists:list literally:liter literals:liter little:littl lives:live lj loadable:loadabl loadableeedly:loadablee
loadableiciti:loadabl loadableing:loadabl loadableizing:loadabl loaded:load locale:local locales:local locally:local locals:local localsancy:locals
localseedly:localse localsent:locals localsicate:locals localsism:locals localsiviti:locals locator:locat locators:locat locktype:locktyp log
logability:logabl logarithmic:logarithm logency:logenc logged:log logging:log logical:logic logicalency:logical logicalful:logic logicalizing:logic
logicalous:logical logins:login logiveness:logiv logs:log logsic logsiciti:logsic logsies:logsi lomacl lomaclabli:lomacl lomaclic:lomacl
lomaclism:lomacl lomacls:lomacl longer lookahead looks:look lookups:lookup loop loopback looped:loop loops:loop loose:loos loserency:loser
losering:loser loserlessli:loserless loss losseseed:lossese lossesing:losses losseslessli:lossesless lossy:lossi lowabli:lowabl lowancy:lowanc
lowedly:low lower lowercased:lowercas lowering:lower lowersation:lowers lowerseedly:lowerse lowerses:lowers lowersism:lowers lowersment:lowers lowest
lowicate:lowic lows:low luxuriated:luxuri lying:lie lyingency:lyingenc lyingiciti:lyingic lyingized:lyingiz lyingly:ly machin machine:machin
machinery:machineri machines:machin magic magnitudes:magnitud mailboxes:mailbox main maintained:maintain maintenance:mainten majority:major make
makes:make making:make malformed:malform managed:manag mandatory:mandatori mandatoryality:mandatory mandatoryation:mandatory mandatoryative:mandatory
mandatoryical:mandatory many:mani markers:marker markersality:markers markersenci:markers markersing:markers markersize:markers markersor masked:mask
masking's:mask maskingancy:masking maskinges:masking maskingli:masking masks:mask masterable:master masteration:master masteric:master
masterous:master matched:match matches:match materializes:materi matview matviews:matview maximal:maxim maxwords:maxword maybe:mayb mcrpible:mcrpibl
mcrpive mcrply:mcrpli mdy:mdi meaningful:meaning meaningless measurable:measur measure:measur measuresency:measures measuresfulli:measures
measuresied:measuresi measuresogi measuresous:measures meetant meetes:meet meetfulli:meet meetiviti:meetiv meetly:meet members:member membership
memberships:membership memoization:memoiz ment merge:merg merged:merg merges:merg mergesal:merges mergesancy:merges mergeseed:mergese
mergesicity:merges mergesizer:merges mergeslessli:mergesless merging:merg messages:messag metapages:metapag metaphone:metaphon methods:method
metrics:metric mg microarchitectures:microarchitectur micros:micro midnight midpoint migration:migrat mil milestone:mileston milestones:mileston
mils:mil minfreq minimal:minim minutesation:minutes minutesbli:minutesbl minuteseed:minutese minuteslessli:minutesless minutesousness:minutes
minvalue:minvalu minvalueable:minvalu minvalueabli:minvalu minvalueative:minvalu minvaluees:minvalue minvaluefulness:minvalu minvalueness:minvalu
minwords:minword minwordsaliti:minwords minwordsfulness:minwords minwordsibility:minwords minwordsic:minwords minwordsied:minwordsi
minwordsingly:minwords mismatched:mismatch mismatches:mismatch misread misses:miss mississippi mistakes:mistak mixanci:mixanc mixency:mixenc
mixingly:mix mixion mnr mnrative:mnrativ mnribility:mnribil mnrible:mnribl mnricate:mnricat mnried:mnri mnry:mnri mod modification:modif
modifier:modifi modify:modifi modules:modul mol moments:moment mon mondayalism:monday mondayance:monday mondayative:monday mondayibility:monday
mondayness:monday money monitoring:monitor monotonicable:monotonic monotonical:monoton monotonicedly:monoton monotonicli:monoton
monotonicment:monotonic moonency:moonenc moones:moon mooniviti:mooniv moscow motivated:motiv mounted:mount movesabli:moves movesaliti:moves
movesate:moves movesement:moves movesize:moves moving:move mr ms msecs:msec msgable:msgabl msgize multidimensional:multidimension multipleable:multipl
multipleant:multipl multipleies:multiplei multiples:multipl multiplication:multipl multiplier:multipli multiplying:multipli multiranges:multirang
mutable:mutabl mutation:mutat mutations:mutat my! nagle:nagl named:name namein namely:name nameout namespace:namespac naming:name
nanoseconds:nanosecond napping:nap narrow narrowing:narrow ndigits:ndigit nearly:near needs:need negate:negat negated:negat negation:negat
negationational:negation negationence:negation negationentli:negation negationes:negation negationousness:negation negations:negat negatives:negat
neither networks:network newerancy:newer newerement:newer neweres:newer newerism:newer newers':newer newline:newlin newly:newli news
nextvaleed:nextvale nextvaling:nextval nextvalization:nextval nextvalized:nextval nextvaly:nextvali nhost nibble:nibbl nj nk nlike nmat
nmultiple:nmultipl nn no! nobody:nobodi node nodes:node nodotalism:nodot nodotational:nodot nodotedly:nodot nodotfulness:nodot nodotive:nodot
nodotization:nodot noise:nois nonadjacent:nonadjac nonblocking:nonblock nonce:nonc nonces:nonc noncomment:noncom nondefault nonempty:nonempti
noneuroency:noneuro noneurofulli:noneuro noneuroies:noneuroi noneuroogy:noneuroogi nonintegral:nonintegr nonnull:nonnul nonparticipating:nonparticip
nonsequentially:nonsequenti normalizes:normal not! notation:notat noted:note notes:note nothing:noth notice:notic notifications:notif noting:note
novosibirsk nowhere:nowher nsi nsim nspaclative:nspaclat nspacleed:nspacle nspaclogy:nspaclog nspli nsplitational:nsplitat nsplitiviti:nsplitiv
nsplitized:nsplitiz nsplitlessli:nsplitless nsplity:nspliti nul null numberedant:numbered numberedied:numberedi numberedies:numberedi
numberedli:numbered numerator:numer numeric:numer nummultirange:nummultirang numrange:numrang numsable:numsabl numsaliti:numsal numscans:numscan
numsicity:numsic numslessli:numsless objnamespace:objnamespac objsubid observability:observ observable:observ observation:observ observations:observ
observed:observ observing:observ obtain obtainalize:obtain obtainative:obtain obtainbli:obtainbl obtainenci:obtain obtainousli:obtain
occurrence:occurr occurrences:occurr occurs:occur octets:octet october:octob offending:offend offer offering:offer often oidin oids:oid oidvector ok
okm oldest omits:omit omskable:omskabl omskion omskization:omskiz omskousli:omskous omsks':omsk on! once! one ones:one only! opaque:opaqu opc
opcdefault opcmethod opcnamespace:opcnamespac open opened:open opening:open opens:open operand operates:oper operatesate:operates operatesic:operates
operatesingly:operates operateslessli:operatesless operatesogi operation:oper operationabli:operation operationality:oper operationbli:operationbl
operationical:operation operations:oper operator:oper operators:oper opfname:opfnam opfowner:opfown opr oprcanmerge:oprcanmerg oprcode:oprcod oprcom
",
r"
oprentli:oprent oprful:opr oprjoinal:oprjoin oprjoinant:oprjoin oprjoinied:oprjoini oprjoinism:oprjoin oprname:oprnam oprnamespace:oprnamespac
oprnegate:oprneg oprowner's:oprown oprownerabli:oprowner oprownerentli:oprowner oprownerible:oprowner oprowneriveness:oprowner oprowneriviti:oprowner
optimistic:optimist optimize:optim optimizerence:optimizer optimizerize:optimizer optional:option or! ordered:order orders:order ordinality:ordin
ordinary:ordinari org orphanate:orphan orphanator:orphan orphanenci:orphan orphanible:orphan orphanical:orphan others:other ousness:ous out!
outage:outag outcomes:outcom outgoing:outgo outing outline:outlin outlive:outliv outlivesation:outlives outliveser:outlives outlivesization:outlives
outliveslessli:outlivesless outputs:output outside:outsid outstanding:outstand overflowed:overflow overflowing:overflow overflows:overflow
overloads:overload override:overrid overrides:overrid oversize:overs overview overwrite:overwrit owned:own owneral:owner ownereedly:ownere
ownerentli:owner owneringly:owner owners:owner ownership ownershipability:ownership ownershipized:ownership owning:own owns:own pacificenci:pacific
pacificiviti:pacific pacificized:pacific packingator:packing packingeedly:packinge packinging:packing packingingly:packing packingiviti:packing
pads:pad pagination:pagin pairing:pair pairs:pair pairwise:pairwis panics:panic parallelized:parallel paramabli:param paramance:param paramanci:param
paramed:param parameed:parame parameterentli:parameter parameteried:parameteri parameteringly:paramet parameteriviti:parameter parameters:paramet
parentence:parent parentfulli:parent parenthesized:parenthes parents:parent parents':parent parname:parnam parse:pars parsing:pars partative:partat
partattrs:partattr partentli:partent partexprs:partexpr partial partic partition:partit partitioned:partit partitionwise:partitionwis parts:part
partstrat passed:pass passing:pass passwdant passwdation:passwdat passwdator:passwdat passwdency:passwdenc passwdfulness:passwd passwdicate:passwdic
patch pathological:patholog patience:patienc pattern patterns:pattern patternsancy:patterns patternsement:patterns patternsies:patternsi
patternslessli:patternsless patternsness:patterns pause:paus pauses:paus pend pending:pend peralta perfectly:perfect period periodically:period
permanent:perman permission:permiss permitative:permit permiter:permit permitizer:permit permitli:permit perms:perm permutations:permut
permuteation:permut permuteator:permut permuteical:permut permutely:permut permutey persisted:persist persistence:persist persisting:persist
persists:persist pgcrypto pgdump phases:phase phasesator:phases phaseser:phases phasesiviti:phases phasesizing:phases phasesousness:phases
philips:philip phraseancy:phraseanc phraseedly:phrase phraseical:phraseic phraseiveness:phraseiv phraseousli:phraseous phrases:phrase phys
physical:physic physically:physic physiological:physiolog picked:pick picks:pick picture:pictur pictures:pictur pid pin pinned:pin pinning:pin
pins:pin pinseedly:pinse pinsency:pinsenc pinsibility:pinsibl pipeline:pipelin pivots:pivot pk placeholder:placehold placeholders:placehold
places:place planes:plane planned:plan planning:plan plans:plan platforms:platform plausible:plausibl plpgsql pointers:pointer poisoned:poison pol
policies:polici policy:polici policyname:policynam polpermissive:polpermiss poly:poli polymorphic:polymorph poolers:pooler pooling:pool populate:popul
populated:popul populateded:populated populatedency:populated populatedical:populated populatedment:populated population:popul portable:portabl
portator:portat ports:port position's:posit positionancy:position positioning:posit positions:posit positive:posit posix possible:possibl
postgres:postgr posting:post postmaster:postmast powers:power powfentli:powfent powfiveness:powfiv ppi pre precedence:preced preceding:preced
precise:precis precision:precis predates:predat predicate:predic predicates:predic pref preference:prefer preferring:prefer prefers:prefer prefs:pref
preload preloaded:preload preloading:preload premature:prematur prepare:prepar prepared:prepar prepares:prepar presence:presenc preserve:preserv
preserved:preserv preserves:preserv presortedingly:presorted presortedized:presorted presortedogy:presortedogi pretty:pretti prev preview
previously:previous primary:primari primeence:primeenc primefulli:prime primefulness:prime primeizing:primeiz primeness:prime primes:prime
primitives:primit principal:princip printed:print prints:print private:privat privtype:privtyp prk proallargtypes:proallargtyp
proargdefaults:proargdefault proargmodes:proargmod proargtypes:proargtyp problems:problem procedure:procedur proceed processedible:processed
processedment:processed processedous:processed processors:processor proconfigality:proconfig proconfiger:proconfig proconfigiciti:proconfig
proconfigized:proconfig produce:produc produceanci:produc produced:produc producees:produce produceic:produc producely:produc producers:produc
production:product products:product profiles:profil profiling:profil programs:program prohibition:prohibit projection:project projects:project
proleptic:prolept promise:promis promises:promis promising:promis promoteingly:promot promotely:promot promoteousli:promot promoting:promot
promotion:promot proname:pronam pronargdefaults:pronargdefault propagate:propag propagates:propag proparallel property:properti proposals:propos
proposed:propos prosqlbody:prosqlbodi prosrcate:prosrcat prosrcizing:prosrciz prosrcli:prosrc prosrcy:prosrci protects:protect provedibility:proved
provedive:proved provedli:proved provenanci:proven provenentli:proven provenical:proven proveniveness:proven proveniviti:proven provesality:proves
provesate:proves provesator:proves provesization:proves provesly:provesli provider:provid provisional:provision provisioned:provis prqual prrelid
prsheadline:prsheadlin prsnamespace:prsnamespac prsstart prstoken pruned:prune prunedance:pruned prunedational:pruned pruneded:pruned prunedent:pruned
prunedization:pruned pss pubinsert public publisher:publish pubowner:pubown punct pureeed:puree pureence:pureenc purefulli:pure pureization:pureiz
pureize:pureiz purposes:purpos pushed:push pushes:push pushing:push putanci:putanc putation:putat putement putible:putibl ql qu quadratic:quadrat
qualification:qualif qualifier:qualifi qualifiers:qualifi qualifying:qualifi quantifier:quantifi quantify:quantifi quantize:quantiz quantum
queried:queri questions:question queues:queue quirks:quirk quote:quot quoting:quot races:race rad radices:radic rails:rail raised:rais
raisingalism:raising raisingance:raising raisingement:raising raisingicate:raising raisinging:raising randence:randenc randiciti:randic
randiveness:randiv randiviti:randiv randized:randiz randomized:random ranges:rang rates:rate ratio rattle:rattl rattled:rattl rattleupence:rattleup
rattleupiviti:rattleup rattleuply:rattleupli rattleupness:rattleup rattleupogi rc reach readable:readabl readersate:readers readersative:readers
readersator:readers readersenci:readers readersentli:readers readersicity:readers readings:read readsance:readsanc readsfulness:reads
",
r"
readsible:readsibl readsizer:readsiz real rebases:rebas rebinding:rebind rebinding's:rebind rebindingative:rebinding rebindingbli:rebindingbl
rebindinged:rebinding rebindingy:rebindingi rebinds:rebind rebound receipt received:receiv receives:receiv rechecksement:rechecks
rechecksfulli:rechecks rechecksied:rechecksi rechecksize:rechecks rechecksized:rechecks recipients:recipi reciprocal:reciproc reclaim reclaims:reclaim
reclamation:reclam recognition:recognit recommendations:recommend reconstructs:reconstruct recorded:record recording:record recordset recover:recov
recoverable:recover recovered:recov recovering:recov recoversalize:recovers recoversator:recovers recoverseedly:recoverse recoversence:recovers
recoversiciti:recovers recoversiveness:recovers rectangular recurses:recurs recursive:recurs recursively:recurs recyclingator:recycling
recyclingibility:recycling recyclingment:recycling recyclings:recycl redirected:redirect redistribute:redistribut reduced:reduc reduction:reduct
reductions:reduct refer referate:refer referative:refer referator:refer reference:refer references:refer referentli:refer reflectedative:reflected
reflectedement:reflected reflectedic:reflected reflectedousness:reflected refname:refnam refresh refreshing:refresh refusals:refus
refusalsence:refusals refusalsency:refusals refusalsfulness:refusals refusalsizing:refusals refuse:refus refusing:refus refusingicate:refusing
refusingism:refusing refusingive:refusing refusingousness:refusing regclassin regclassout regcollationin regconfigin regconfigout
regdictionary:regdictionari regdictionaryin regions:region registerance:register registered:regist registerful:regist registericity:register
registerive:register registerment:register registration:registr registry:registri regnamespacein regoper:regop regoperator:regoper regprocedurein
reindex reindexed:reindex reissue:reissu reissues:reissu relallvisible:relallvis relam relaxed:relax releases:releas releasing:releas
relfilenode:relfilenod relhasrules:relhasrul relies:reli relispartition:relispartit relispopulated:relispopul relminmxid relname:relnam
relocatable:relocat relocated:reloc reloftype:reloftyp relowner:relown relpersistence:relpersist relrewrite:relrewrit reltoastrelid rely:reli
remainder:remaind remainders:remaind remaining:remain remember:rememb remote:remot removeative:remov removed:remov removedfulli:removed
removediciti:removed removediveness:removed removedize:removed removedlessli:removedless removeic:remov removeicate:remov removeive:remov
removes':remov rename:renam renamed:renam renameic:renam renameizing:renam renamelessli:renameless renameogy:renameogi renames:renam renaming:renam
render reopen reopening:reopen reorder reordering:reorder rep repair repaired:repair reparse:repars repeated:repeat repeatedly:repeat repeating:repeat
repeats:repeat repetition:repetit repinning:repin repinningency:repinning repinninger:repinning repinningies:repinningi replace:replac replaced:replac
replacement:replac replaces:replac replay replays:replay replica replicas:replica replicasality:replicas replicasanci:replicas replicased:replicas
replicate:replic replicated:replic replication:replic replies:repli reply:repli report reported:report represent:repres representable:represent
represented:repres reproduced:reproduc reproduces:reproduc reproducing:reproduc reproduction:reproduct requested:request requests:request
required:requir requirement:requir requirements:requir requires:requir reruns:rerun resamples:resampl rescanning:rescan reserved:reserv
reserved's:reserv reservedative:reserved reservedeedly:reservede reservedousness:reserved reserveds:reserv reserves:reserv reserving:reserv
resident:resid resnais:resnai resolve:resolv resolved:resolv resolves:resolv resolving:resolv resource:resourc respect respects:respect respond
responses:respons restage:restag restarting:restart restarts:restart restartsate:restarts restartseedly:restartse restartsent:restarts
restartsive:restarts restored:restor restores:restor restoring:restor restrict restricted:restrict restriction:restrict restrictive:restrict
restricts:restrict result resultate:result resultation:result resultement:result resulting:result results:result resulty:resulti retains:retain
retention:retent retrieve:retriev retrying:retri returned:return reused:reus reusedability:reused reusedational:reused reusedentli:reused
reusedes:reused reusedicate:reused reuses:reus revative:revat revent reverse:revers reversed:revers reversing:revers revert reviews:review
revocation:revoc revogy:revogi revoke:revok revoked:revok revokes:revok revolutions:revolut revs':rev rewrite:rewrit rewriter:rewrit rewrites:rewrit
rewriting:rewrit rhsful rhsness rhsor rights:right ring rivalsative:rivals rivalsement:rivals rivalsical:rivals rivalsied:rivalsi
rngcanonical:rngcanon rngsubopc ro robust rogier rolbypassrls:rolbypassrl rolconnlimit rolealiti:roleal roleator:roleat roleize:roleiz rolement
roles:role rolled:roll rolling:roll rolls:roll rolname:rolnam rolsuper:rolsup roots:root roughly:rough rounded:round roundedant:rounded
roundedational:rounded roundedence:rounded roundedicate:rounded roundedly:round rounds:round routes:rout routine:routin routines:routin
routinesation:routines routinesational:routines routinesence:routines routinesfulli:routines routinesies:routinesi routinesing:routines rows:row rpad
rr rtrim rule runner runners:runner running:run runtimeanci:runtim runtimeiciti:runtim runtimeized:runtim runtimes:runtim rust rw rx sadation:sadat
sadence:sadenc sadizing:sadiz salesenci:sales salesfulness:sales salesli salesogy:salesogi saltsalt same! sameuser:sameus sampled:sampl sampling:sampl
san sasl sat satisfied:satisfi satisfies:satisfi saturating:satur saveation:saveat savebli:savebl saveful:save saveicate:saveic saveness:save
savepoint savepoints:savepoint saves:save sawabli:sawabl sawibility:sawibl sawiciti:sawic sawize:sawiz say saying:say scaled:scale scaledabli:scaled
scaledaliti:scaled scaledency:scaled scaledful:scaled scaledness:scaled scaling:scale scanner scannerabli:scanner scannericiti:scanner
scannerizing:scanner scanneror scanning:scan scheduler:schedul schedules:schedul schema schemaabli:schemaabl schemaance:schemaanc schemaency:schemaenc
schemaizing:schemaiz schemas:schema science:scienc scientific:scientif scoped:scope script scripted:script scripts:script scriptsality:scriptsal
scriptsalize:scriptsal scriptsative:scriptsat scriptsies:scriptsi scriptsizing:scriptsiz seal sealing:seal search searchable:searchabl
searchalism:searchal searchation:searchat searchative:searchat searched:search searching:search searchive:searchiv searchizing:searchiz
secondate:second secondfulness:second secondiviti:second secondized:second secondness:second seconds:second secrets:secret secs:sec secsable:secsabl
secsate:secsat secsibility:secsibl secsized:secsiz securityational:security securityies:securityi securitylessli:securityless securityous:security
seeds:seed seen segments:segment select selectaliti:select selected:select selectenci:select selectency:select selection:select selections:select
",
r"
selectiviti:select selectivity:select selector selects:select selectser:selects selectsibility:selects selectsing:selects semialism:semial
semiative:semiat semicolons:semicolon semiive:semiiv senderability:sender senderic:sender sendericate:sender sendericiti:sender senderied:senderi
senders:sender sending:send sensitively:sensit sentinel sentinels:sentinel sentinelsanci:sentinels sentinelsies:sentinelsi sentinelsizer:sentinels
sentinelsly:sentinelsli separating:separ separators:separ seqcycle:seqcycl seqdeps:seqdep seqincrement:seqincr seqrelid seqs:seq sequencer:sequenc
sequences:sequenc sequencesible:sequences sequencesicity:sequences sequencesiveness:sequences sequencesment:sequences sequencesous:sequences
sequentially:sequenti serializability:serializ serialize:serial serializes:serial series:seri served:serv servers:server serves:serv
serviceator:servic serviceenci:servic serviceizing:servic serviceousness:servic services:servic sessions:session setancy:setanc setational:setat
seted:sete seteedly:sete setfalse:setfals setrole:setrol sets:set settings:set settled:settl settrue:settru setweight several:sever severity:sever
sfloataliti:sfloatal sfloatality:sfloatal sfloatingly:sfloat sfloatize:sfloatiz shadowed:shadow shadows:shadow shapes:shape sharding:shard shell
shipalize:shipal shipion ships:ship shorter shortest shot should! showing:show shown shrunkalism:shrunkal shrunkization:shrunkiz shrunkizer:shrunkiz
shuffles:shuffl shutdowns:shutdown shuts:shut shutting:shut sibling:sibl siblings:sibl side sigma signal signals:signal signatures:signatur
significand significant:signific signs:sign silences:silenc silently:silent silentlyaliti:silently similarities:similar similarity:similar
simple:simpl simultaneous:simultan sin since:sinc singapore:singapor singl singly:singl site sizes:size ski skies:sky skip skipped:skip skipping:skip
skips:skip skipsanci:skipsanc skipsful:skips skipsibility:skipsibl skis:ski sky sky's:ski skyability:skyabil skyal skyency:skyenci skyized:skyiz
skyogy:skyogi slash slavic slices:slice slots:slot slotted:slot smaller smith snapshots:snapshot snowball:snowbal so! sockets:socket softens:soften
someone:someon sonnet sort sortate:sortat sortent sortible:sortibl sorting:sort sortiveness:sortiv sortogy:sortogi sorts:sort sources:sourc space
spaced:space spaces:space spanish spanishative:spanish spanishator:spanish spanishful:spanish spanishing:spanish spanishization:spanish
spansanci:spansanc spansator:spansat spansness:spans spansy:spansi sparse:spars spawn spclocation:spclocat speaks:speak specific:specif
specification:specif specify:specifi specs:spec speculative:specul spelled:spell spelling:spell spellings:spell spencer spencerability:spencer
spenceral:spencer spenceranci:spencer spenceric:spencer spencericity:spencer spenceringly:spencer spikes:spike spikesalism:spikes spikesanci:spikes
spikesancy:spikes spikesedly:spikes spikesousli:spikes spilling:spill spillingence:spilling spillingentli:spilling spillingibility:spilling
spillingiveness:spilling spills:spill spine splitn splits:split splittingbli:splittingbl splittingful:splitting splittingical:splitting
splittings:split spurious spuriousancy:spurious spuriouseedly:spuriouse spuriouses:spurious spuriousfulness:spurious spuriousied:spuriousi
spuriousiviti:spurious sq sqlalchemy:sqlalchemi sqlascii sqlbase sqlstate square:squar srfedly:srfed srfization:srfizat srvoptions:srvoption ss ssl st
staattnum's:staattnum staattnumbli:staattnumbl staattnumibility:staattnum staattnumic:staattnum staattnumly:staattnum stacked:stack staging:stage
staleational:staleat staleed:stale staleence:staleenc stall stalls:stall stamp stamped:stamp stampiciti:stampic stampizer:stampiz stampment
stampness:stamp stamps:stamp standbys:standbi standbysal:standbys standbysiviti:standbys standbysized:standbys standbyslessli:standbysless
stands:stand starelid stars:star start starts:start states:state statically:static statioible:statioibl statioies:statioi statistics:statist status
statuses:status statusesanci:statuses statusesator:statuses statusesence:statuses statusesism:statuses stavalues:stavalu stawidthation:stawidth
stawidthbli:stawidthbl stawidthied:stawidthi stawidthli:stawidth stawidthor stawidthousness:stawidth stayed:stay stays:stay std stdence:stdenc stderr
stdized:stdize stemmed:stem stems:stem stillabli:stillabl stilledly:still stilleed:stille stillicate:stillic stillogi:stillog stillor
stockholmalism:stockholm stockholmfulness:stockholm stockholmiciti:stockholm stockholmingly:stockholm stockholmous:stockholm stopped:stop
stoppingality:stopping stoppinging:stopping stoppingize:stopping stoppinglessli:stoppingless stoppingousness:stopping stops:stop stopsate:stopsat
stopses:stops stopsingly:stops str straddle:straddl straight stream streamed:stream streams:stream streamsalism:streamsal streamsator:streamsat
streamsiciti:streamsic streamsingly:streams streamsogy:streamsogi strength string strings:string strip strips:strip stripsative:stripsat
stripsence:stripsenc stripsiviti:stripsiv stripsogy:stripsogi struct structural:structur structured:structur stubs:stub stxkeys:stxkey stxstattarget
style styled:style styledenci:styled styledfulness:styled stylediciti:styled styledicity:styled styledogy:styledogi styles:style subbinary:subbinari
subexpressions:subexpress subfailover:subfailov subjects:subject submatch subowner:subown subpasswordrequired:subpasswordrequir subplan subs:sub
subscribe:subscrib subscriber:subscrib subscripting:subscript subsets:subset subskiplsn subslotname:subslotnam substituting:substitut
substitution:substitut subtracting:subtract subtraction:subtract subtransaction:subtransact subtree:subtre subworded:subword subwordful:subword
succeed succeeded:succeed success successful:success suched:such suchency:suchenc suchicity:suchic suchs':such suffice:suffic suffix suggests:suggest
suitable:suitabl suite:suit sum sumcount summarised:summaris summarizes:summar summed:sum summerabli:summer summeration:summer summerency:summer
summerical:summer summerive:summer sums:sum superuser:superus superuserable:superuser superuserance:superuser superusered:superus superusering:superus
superuseriviti:superuser superusery:superuseri supervisor supplied:suppli supplies:suppli supply:suppli supplyinged:supplying supplyinges:supplying
supplyingly:suppli supported:support supports:support suppressed:suppress surely:sure surprising:surpris surveyation:survey surveyative:survey
surveyentli:survey surveyfulness:survey surveyingly:survey surveylessli:surveyless surviving:surviv survivors:survivor swallows:swallow swapped:swap
swaps:swap swarm switch sxact sydney symbolic:symbol symbolsabli:symbols symbolsentli:symbols symbolsingly:symbols symbolslessli:symbolsless
symbolsment:symbols symmetric:symmetr synced:sync synchronization:synchron synonyms:synonym syntax syntaxency:syntax syntaxion syntaxive:syntax
syntaxizing:syntax syntaxous:syntax synthetic:synthet sysality:sysal sysation:sysat sysational:sysat sysbench sysiveness:sysiv system
systemabli:system systemator:system systemeed:systeme ta tabc tablename:tablenam tablespace:tablespac tabs:tab tabsable:tabsabl tabsousness:tabsous
",
r"
tagged:tag tags:tag taints:taint takeover:takeov takeover's:takeov takeoverability:takeover takeoveraliti:takeover takeoverence:takeover
takeoverful:takeov takeovericiti:takeover takes:take talks:talk tamper tan tanh targetation:target targeted:target targetedly:target
targetibility:target targeting:target targetive:target targets:target tcpical tcpied:tcpi tellerance:teller tellered:teller tellerful:teller
tellerizing:teller tellerli:teller tellerogy:tellerogi tellers:teller template:templat temporalabli:temporal temporalal:temporal
temporalement:temporal temporalentli:temporal temporalism:tempor temporaliviti:temporal temporaries:temporari temporarily:temporarili
temporary:temporari tens:ten terminal:termin terminate:termin terminated:termin termsicate:termsic termsied:termsi termsor termsy:termsi
testable:testabl testing:test tg tgdeferrable:tgdeferr tgisinternal:tgisintern tgnewtable:tgnewtabl tgoldtable:tgoldtabl tgparentid tgt tgtype the!
there! therefore:therefor theyeed:theye theyenci:theyenc theyfulli:they thing this! those! thousands:thousand threads:thread threshold
thresholds:threshold through! thurs:thur thusance:thusanc thusence:thusenc thuses:thuse thusized:thusiz thusogy:thusogi tic tick ticket ticks:tick
ticksaliti:ticksal ticksence:ticksenc ticksize:ticksiz tidable:tidabl tidational:tidat tidfulness:tid tidize:tidiz tidment tidout tiers:tier ties:tie
tig tightly:tight tilde:tild tildeing:tild tildes':tild timed:time timelines:timelin timeouts:timeout timezonesable:timezones timezonesentli:timezones
timezonesets:timezoneset timezonesibility:timezones timezonesiciti:timezones timezonesization:timezones timezonesness:timezones tinyicate:tinyic
tinying:tini tinyousness:tinyous tionalaliti:tional tionalic:tional tionalized:tional tionalness:tional tionals':tional tionaly:tionali tip title:titl
tmplnamespace:tmplnamespac to! today toggle:toggl token tokenizing:token tokens:token tokidability:tokid tokideed:tokide tokides:tokid tokidly:tokid
tokidment:tokid told tolerate:toler tombstone:tombston too! toolchain topic touching:touch touchingational:touching touchinger:touching toward
towards:toward tp tqx tracebli:tracebl traceizing:traceiz traceousness:traceous tracked:track tracking:track tracks:track trail trailing:trail
transactionally:transact transactionid transient transition:transit transitions:transit translate:translat translation:translat transmits:transmit
transplant transports:transport transpose:transpos trap treated:treat treatingbli:treatingbl treatingic:treating treatingive:treating
treatingness:treating treatsbli:treatsbl treatsized:treatsiz treatsogy:treatsogi trees:tree trials:trial tries:tri trigger triggerant:trigger
triggerement:trigger triggers:trigger triggers':trigger trigramate:trigram trigramation:trigram trigrames:trigram troubled:troubl truncates:truncat
trusts:trust trustsanci:trustsanc trustsate:trustsat trustsingly:trusts trustsion tsquery:tsqueri tsrange:tsrang tstz tstzrange:tstzrang ttru ttrue
tues:tue tuesday's:tuesday tuesdayibility:tuesday tuesdayical:tuesday tuesdayion tuesdayousness:tuesday tunes:tune tuning:tune tuples:tupl turned:turn
twice twins:twin two twoancy:twoanci twoiveness:twoiv twoogi txn tying:tie typarray typbasetype:typbasetyp typcollation:typcol type typealism:typeal
typeative:typeat typed:type typelem typeof typinput typmods:typmod typname:typnam typoutput typowner:typown typtype:typtyp typtypealism:typtyp
typtypeator:typtyp typtypeer:typtyp typtypeism:typtyp typtypelessli:typtypeless ubstring:ubstr ubstringal:ubstring ubstringalize:ubstring
ubstringed:ubstring ubstringentli:ubstring ubstringer:ubstring ubstringful:ubstring ubuntu udt uescape:uescap uescapeation:uescap uescapeative:uescap
uescapefulness:uescap uescapeogy:uescapeogi ugli:ug ugly:ugli uint ulaanbaatar umuser:umus umuseralism:umuser umuserational:umuser umuserator:umuser
umuserizing:umuser unaccented:unacc unbounded:unbound unchanged:unchang uncommitted:uncommit unconditional:uncondit unconstrained:unconstrain
undefined:undefin undefinedant:undefined undefinedentli:undefined undefinediviti:undefined undefinedized:undefined undefinedousli:undefined under!
underscore:underscor underscores:underscor undershoots:undershoot undoalize:undoal undoative:undoat undofulli:undo undoicate:undoic undos':undo
unescape:unescap unescaped:unescap unexecuted:unexecut unifies:unifi unify:unifi unindexed:unindex unioned:union unissued:unissu unit units:unit
universally:univers unknown unknownin unknowninizer:unknownin unknowninousli:unknownin unlike:unlik unlink unlinked:unlink unlinking:unlink
unlocked:unlock unnecessary:unnecessari unordered:unord unpack unpin unpinned:unpin unpredictable:unpredict unprivileged:unprivileg
unprotected:unprotect unproved:unprov unquote:unquot unquotes:unquot unreach unreachable:unreach unreached:unreach unrecorded:unrecord
unreferenced:unreferenc unregistered:unregist unrestricted:unrestrict unsafe:unsaf unsorted:unsort untimed:untim untimedbli:untimedbl
untimededly:untimed untimedeedly:untimede untimedful:untimed untimedlessli:untimedless untrusted:untrust untyped:untyp unusable:unus
unusableabli:unusabl unusablebli:unusablebl unusableency:unusabl unusableing:unus unusablelessli:unusableless unused:unus unusual:unusu
unverified:unverifi unwritten updated:updat updatedalism:updated updatedency:updated updatedent:updated updateder:updated updatedizer:updated
updatedy:updatedi upgraded:upgrad uppercase:uppercas upserts:upsert us usebypassrls:usebypassrl useconfig usename:usenam user userepl userid
username:usernam usernames:usernam usize:usiz usual usuallyalize:usually usuallyance:usually usuallyate:usually usuallyator:usually usuallyedly:usual
usuallyogy:usuallyogi utilities:util vacancy:vacanc vacant vacuumed:vacuum vacuuming:vacuum vacuumingance:vacuuming vacuumingeed:vacuuminge
vacuumingement:vacuuming vacuumingion vacuumingized:vacuuming val validated:valid validates:valid validating:valid validation:valid validity:valid
valiveness:valiv valiviti:valiv valizer:valiz value:valu valuntil vanished:vanish varchar variable:variabl variants:variant varies:vari vars:var
vartype:vartyp varying:vari vbad vectorsational:vectors vectorser:vectors vectorsive:vectors vectorsizing:vectors ver verbatim verbauwhede:verbauwhed
vered:vere vericity:veric veries:veri verification:verif verifiers:verifi verify:verifi verize:veriz vers':ver versions:version very! viable:viabl
view viewname:viewnam views:view violated:violat violates:violat violation:violat virtual virtualxid visibility:visibl visible:visibl visibly:visibl
vladivostok voiding:void voids:void volume:volum vote vowels:vowel vowelsal:vowels vowelsance:vowels vowelsfulli:vowels vowelsiciti:vowels vtrue
waiter waits:wait wakeal wakeance:wakeanc wakeation:wakeat wakeicate:wakeic waking:wake walk walsender:walsend warm warning:warn warnings:warn way wd
we! weekator:weekat weeker weekive:weekiv weeklessli:weekless weigh weight wellement wellicate:wellic wellingly:well welliveness:welliv
wellized:welliz wells':well wereal wereative:wereat wereence:wereenc wereent what! whatever:whatev whenever:whenev where! wherever:wherev whether
",
r"
whetheral:whether whetheralize:whether whetherousli:whether whethers:whether whethery:whetheri whole whom! why! widening:widen widths:width
widthseed:widthse widthsicate:widthsic widthsied:widthsi widthsize:widthsiz widthsizing:widthsiz wild wildcards:wildcard will! willanci:willanc
willfulness:will willive:williv wins:win winter with! within without worker workspace:workspac workspaces:workspac workstreams:workstream
worktables:worktabl wrapped:wrap wraps:wrap writelnational:writeln writelneed:writelne writelnentli:writeln writelnment:writeln writelnousness:writeln
writing:write wrong www xad xaf xdigit xedable:xedabl xedational:xedat xedence:xedenc xedies:xedi xedizing:xediz xef xi xidation:xidat xider
xides:xide xidicate:xidic xidism xml xmlexists:xmlexist xmlforest xmlnamespaces:xmlnamespac xmlpi xmlrootabli:xmlrootabl xmlrootal
xmlrootaliti:xmlrootal xmlrootes:xmlroot xmlrootive:xmlrootiv xmlserialize:xmlserial xysum y yakutsk year yes yesterday yieldingfulli:yielding
yieldingism:yielding yieldingogy:yieldingogi yieldingy:yieldingi you! your! yourself! youth zero's:zero zeroed:zero zeroedly:zero zeroeed:zeroe
zeroes:zero zipal zipbli:zipbl zipicate:zipic zipogy:zipogi zstdalize:zstdaliz zstdancy:zstdanci zstdfulness:zstdful zstdible:zstdibl
",
];

/// 4269 words with what `french_stem` makes of each, in the same notation.
pub const FRENCH: [&str; 13] = [
r"
abandonner:abandon abeille:abeil abeilles:abeil abondance:abond absolument:absolu accélération:accéler acheter:achet acheté:achet achetons:acheton
acheteuse:achet action actionnaire:actionnair activité:activ activités:activ actuellement:actuel administration:administr adorable:ador
affaires:affair agaçant:agac agaçait:agac agréable:agréabl aiguë:aigu aïeul aïeux ailleurs:ailleur aimable:aimabl aimer:aim aimait:aim aimerions:aim
ainsi:ains allemand allèrent ambiguïté:ambigu ambiguë:ambigu amitié:amiti amour amoureuse:amour amoureux:amour amoureusement:amour ancienne:ancien
anciennement:ancien animaux:animal année:anné années:anné annonçait:annonc annuellement:annuel antiquaire:antiquair août appel appeler:appel
appelle:appel appellent apparemment:apparent apprentissage:apprentissag archéologie:archéolog archéologique:archéolog ardemment argent
artistique:artist assassinat assurément:assur atelier:ateli attentivement:attent attraction:attract audacieuse:audaci aujourd'hui autorité:autor
autrefois avantageux:avantag avoir ayant! baïonnette:baïonnet balayer:balai balaie:balai balayeur bateau bateaux:bateau beauté:beaut beaucoup
belle:bel belles:bel bienveillance:bienveil blanche:blanch blancheur bleue:bleu bleus boeuf bonheur bonne:bon bouquet bouteille:bouteil
bouteilles:bouteil brièvement:briev bruyamment:brui bureaux:bureau cadeau cadeaux:cadeau campagne:campagn canoë:cano capacité:capac capitale:capital
capricieuse:caprici caractéristique:caractérist célèbre:célebr célébration:célebr certainement:certain chaleureusement:chaleur chanceux
changement:chang changements:chang chanter:chant chantaient:chant chanterais:chant chanteuse:chanteux château châteaux:château chercher:cherch cheval
chevaux:cheval chimique:chimiqu chœur citoyen citoyenne:citoyen civilisation:civilis clarté:clart coïncidence:coïncident colère:coler
collection:collect collègue:collègu combattant:combatt commencement:commenc commençaient:commenc communauté:communaut communautaire:communautair
compagnie:compagn complètement:complet complication:compliqu compréhension:compréhens concevoir conclusion:conclus confiance:confianc
confusément:confus connaissance:connaiss connaître:connaîtr conquérir:conquer conséquence:conséquent considérablement:consider constamment:const
constitution:constitu continuellement:continuel contribution:contribu coopération:cooper coquille:coquill corriger:corrig couleur
courageusement:courag courir:cour créatif création créatrice:créatric crier:cri crièrent:cri cruauté:cruaut cruelle:cruel cruellement:cruel
cuisinière:cuisini culturel culture:cultur curieuse:curieux curieusement:curieux curiosité:curios décision:décis déclaration:déclar défensive:défens
délicieux:délici demeurer:demeur démocratique:démocrat dépendance:dépend dernière:derni dernièrement:derni destruction:destruct deuxième:deuxiem
développement:développ différemment:différent difficulté:difficult dignité:dignit direction:direct directrice:directric discussion:discuss
distribution:distribu docteur document:docu domination:domin donner:don donneraient:don dormir:dorm dormirions:dorm douceur doucement:douc
douleureux:douleur dynamique:dynam échéance:échéanc école:écol économie:économ économique:économ écrivain éducation:éduc égalité:égal élection:élect
électricité:électr élégamment:éleg éléphant:éleph élève:élev émission:émiss empereur employer:emploi employé:emploi employée:emploi emploient
ennuyer:ennui ennuyeux:ennui enregistrement:enregistr enseignement:enseign entièrement:entier environnement:environ épicière:épici
épouvantable:épouvant équipe:équip erreur espagnole:espagnol espérance:esper essayer:essai essaie:essai établissement:établ établissements:établ
éternellement:éternel étoile:étoil étonnamment:éton étrangère:étranger étudiante:étudi évidemment:évident évolution:évolu exactement:exact examen
excellente:excellent exclusivement:exclus existence:existent expérience:expérient explication:expliqu expressif:express extraordinaire:extraordinair
extrêmement:extrêm fabrique:fabriqu fabrication:fabriqu facilité:facil faiblesse:faibless famille:famill fatigué:fatigu faveur féminisme:fémin
fenêtre:fenêtr fermière:fermi festival fièrement:fier figure:figur fille:fill finalement:final finir:fin finissaient:fin finissant:fin finissons:fin
fleurissait:fleur folle:foll fondation:fondat fonction fonctionnement:fonction football formation:format fraîcheur française:français
franchissement:franch français:franc fréquemment:fréquent frontière:fronti gagner:gagn garçon général généralement:général générosité:généros
gentille:gentill géographie:géograph gouvernement:gouvern gouvernementaux:gouvernemental grandeur grandissait:grand gratuitement:gratuit guérison
guerrière:guerri habileté:habilet habituellement:habituel haïr haïssait:haïss harmonieusement:harmoni héroïque:héro héroïsme:héro hésitation:hésit
heureusement:heureux heureux histoire:histoir historique:histor honnêteté:honnêtet hôpitaux:hôpital horriblement:horribl humanité:human
humoristique:humorist identité:ident illusion:illus imagination:imagin immédiatement:immédiat importance:import impossible:impossibl
",
r"
impression:impress incroyablement:incroi indépendance:indépend indicateur:indiqu indicatif:indiqu indication:indiqu industrie:industr infinité:infin
influence:influenc ingénieur inquiétude:inquiétud institution:institu instructif:instruct instruction:instruct intelligence:intelligent
intensité:intens intéressant:intéress internationaux:international inutilement:inutil invasion:invas invisible:invisibl irrégulier:irréguli italien
italienne:italien jalousie:jalous jardinier:jardini jeunesse:jeuness joie:joi jolie:jol joueur journaliste:journal journaux:journal joyeusement:joyeux
jugement:jug justice:justic kiosque:kiosqu laïque:laïqu langage:langag largement:larg lecteur lectrice:lectric légèrement:léger légèreté:légèret
lentement:lent liberté:libert librairie:librair limitation:limit littérature:littératur logique:logiqu longueur lumière:lumi lumineuse:lumin luxueux
lycéen machine:machin magicien magnifique:magnif maïs:maï maïzena:maïzen majesté:majest majorité:major malheureusement:malheur management:manag
manifestation:manifest marché:march mariage:mariag maternelle:maternel mathématiques:mathémat méchanceté:méchancet médicaux:médical meilleure:meilleur
mélancolie:mélancol mélodieux:mélodi mémoire:mémoir merveilleuse:merveil messagère:messager météorologie:météorolog militaire:militair
ministère:minister mobilité:mobil modernisme:modern modification:modif mondiaux:mondial montagneux:montagn morceaux:morceau mouillé:mouill
mouvement:mouv moyenne:moyen musicale:musical musicienne:musicien mutuellement:mutuel mystérieux:mystéri mythologie:mytholog naissance:naissanc naïf
naïve:naïv naïveté:naïvet narration:narrat national nationalité:national nationaux:national naturellement:naturel naturaliste:natural négatif:négat
négation:négat négligemment:négligent nettoyage:nettoyag nettoyer:nettoi neuvième:neuviem niaiserie:niaiser niais:ni nièce:niec niveau
noblesse:nobless nombreux nourriture:nourritur nouvelle:nouvel nouvellement:nouvel nuageux obéissance:obéiss objectif:object obligation:oblig
observatrice:observ occasion:occas océan odieusement:odieux officielle:officiel opération:oper opposition:opposit optimisme:optim
ordinairement:ordinair organisation:organis originalité:original ouvrière:ouvri païen païenne:païen paiement:pai paraître:paraîtr paresseux:paress
parfaitement:parfait parisienne:parisien parlait:parl parlement:parl parler:parl participation:particip particulièrement:particuli partir:part
passionnément:passion patience:patienc patiemment:patient paysage:paysag paysanne:paysann pêcheur pensif perfection:perfect périlleux:périll
permission:permiss persévérance:perséver personnellement:personnel perte:pert pessimisme:pessim philosophie:philosoph photographique:photograph
physique:physiqu pianiste:pianist pitié:piti placement:plac plaisanterie:plaisanter pleinement:plein poésie:poes poétique:poétiqu politique:polit
polluant:pollu population:popul position:posit possession:possess possibilité:possibil pratiquement:pratiqu précaution:précaut précédemment:précédent
préférence:préférent première:premi premièrement:premi préparatifs:prépar présence:présenc présidentielle:présidentiel pression prévision:prévis
principaux:principal privilège:privileg probablement:probabl production:product profondeur progressivement:progress promesse:promess
prononciation:prononci propriétaire:propriétair prospérité:prosper prudemment:prudent psychologie:psycholog publicité:publiqu puissamment:puiss
punition:punit qualité:qualit quantité:quantit question quotidiennement:quotidien radioactivité:radioact raisonnablement:raison rapidité:rapid
rarement:rar réalisation:réalis réaliste:réalist récemment:récent réception:récept réconciliation:réconcili rédactrice:rédactric réflexion
refroidissement:refroid régulièrement:réguli relatif:relat religieuse:religi remarquablement:remarqu remerciement:remerci renaissance:renaiss
réputation:réput résistance:résist résolution:résolu respectueusement:respectu responsabilité:respons restaurant:restaur réunion réussir:réuss
réussissent:réuss révolution:révolu révolutionnaire:révolutionnair richesse:richess ridicule:ridicul rigoureux:rigour romantique:romant roseau
royaume:royaum rythme:rythm sagesse:sagess saisissant:sais salutation:salut sauvagement:sauvag savamment:sav scientifique:scientif secrètement:secret
sécurité:sécur sensibilité:sensibil sentiment:sent sérieusement:sérieux serveuse:serveux service:servic sévèrement:séver signification:signif
silencieux:silenci simplicité:simpliqu sincèrement:sincer socialisme:social société:societ soigneusement:soigneux solennel solitude:solitud
solution:solut sommeil sorcière:sorci souffrance:souffranc soupçonneux:soupçon soutien spécialement:spécial spontanément:spontan suffisamment:suffis
suisse:suiss supérieurs:supérieur suspicion symbolique:symbol sympathie:sympath systématiquement:systémat tapageur tapis tapisserie:tapisser
technologie:technolog technologique:technolog télévision:télévis température:températur temporaire:temporair terminaux:terminal terrible:terribl
théâtral théologie:théolog tolérance:toler touristique:tourist tradition:tradit traditionnellement:traditionnel tragique:tragiqu traîneau
",
r"
traînant:traîn tranquillement:tranquill travailleuse:travaill travaux:traval trentième:trentiem tristement:trist troisième:troisiem tromperie:tromper
tyrannie:tyrann unanimement:unanim université:univers urgence:urgenc usuellement:usuel utilisation:utilis vaillamment:vaill validité:valid
vaniteuse:vanit variation:variat végétaux:végétal vengeance:vengeanc vérification:vérif véritablement:vérit victorieux:victori vieillesse:vieilless
vieille:vieil violemment:violent violence:violenc virtuosité:virtuos visibilité:visibil vision vitesse:vitess vivacité:vivac voisine:voisin
volontairement:volontair voyage:voyag voyageur voyelle:voyel vraiment:vrai vulnérable:vulner yaourt yeux zoologie:zoolog qu'il l'eau jusqu'à seau loi
lui! oui ou! y! yy ii uu bu é è ée ïe:ï aï oïe:oï ouïe:ouï guë:gu gu qu! que! quai queue:queu ion tion sion mission er ez ier ière:ier ment ement
amment emment issement ation ité if ive aux! eaux:eau euse:eus ç oç reçu reçut plaça:plac plaçons:plaçon mangeais:mang mangeons:mangeon nageant:nag
obligeant:oblig obligeante:oblig songeait:song partageons:partageon nièérui naïeillment miiquences:miiquenc colabilissaient:colabil éablâmes:éabl
haïologativement:haïolog charativement:charat plannus niici:niic nichys:nichy conuit dégusion:dégus imériu payïisme:payïism êeillas:êeil
abëatrice:abëatric yaeillasse:yaeil parologives:parolog réiceaux:réiceau nièeillateurs:nièeillateur quainaye:quainay quaiatelle:quaiatel
challaux:challal naïëît exïusion:exïus glaiqui:glaiqu parreille:parreil ploleraient:plol quaigusion:quaigus abatîmes:abat loinelle:loinel
voyleais:voyl glallissions:glall voyologabilité:voyolog plaablablement:plaablabl réicatrice:réicatric niuui haïyatrice:haïi exérlogie:exérlog
naïablière:naïabli bouguications:bouguiqu nivais:niv joueusaient:joueus loittoi guérenne:guéren voyologuie:voyologui voyeusait:voyeus
éissications:éissiqu ouiicicatifs:ouiic yayiu plaeillassions:plaeil colèratrice:coler couttant:coutt vouyirions:voui miicments:miicment êëer:êë
suva:suv desicité:desiqu glaiver:glaiv ouiissâmes:ouiiss inguer:ingu parieuse:parieux miuie:miu ouiïeille:ouiïeil couicatrice:couiqu quaiça:quaic
parlences:parlenc yaueait:yau créçç:creçç colquaient:colqu voulissions:voul réèrateurs:réèrateur niricité:niriqu niablissement:niabl ploëais:plo
suérissions:suer parïicatrice:parïiqu tapiîtes:tapiît haïchi:haïch inabilions:inabil guéissement loiabilications:loiabil éus plaguiraient:plaguir
inicâmes:inic glannaye:glannay guévés:guev aéettç niènnière:niènni channièrement:channi suyions:suyion guéération:guéérat jouttys:joutty
imabilée:imabil chayais:chai aéllemment:aéllent jouhaux:jouhal payatirions:payat parchi:parch voynés:voyn déetteaux:déetteau exnment coniie:conii
ouiyablement:ouii imiquîmes:imiqu souyas:soui paynnés:paynn desablives:desabl créicais:créic traèris:traer quaivîmes:quaiv bouicît:bouic
partantes:part surirai:sur voyologée:voyolog loiuer:loiu exérif:exer plaiciraient:plaic plaeusy sounerai:soun plaëenne:plaëen payllasse:payll yaissiu
déllives:délliv êologicatifs:êolog bouettiez:bouet couabilîtes:couabil souicité:souiqu voyerions:voi desérier:deséri yaçabilité:yaçabl
voyleuse:voyleux yallivité:yalliv exableusement:exabl tapchment aérlogie:aérlog guéablaient:guéabl naïetta:naïet loitç coliaient:coli conramment:conr
guéëez:guéë créçeux traeillez:traeil aéïoi voyeillative:voyeil parchir:parch niènnis:nienn réveux bouches:bouch ouinnier:ouinni
plaissatrice:plaissatric quailassiez:quail desçativement:desçat yaeusîmes:yaeus naïueant:naïu coulés:coul déettance:déettanc ouiçîtes:ouic
niyette:niyet ouiriez:ouir déquments:déqument rénny conys:cony tapnnas:tapnn plaielle:plaiel évution:évut souriez:sour payérit:payer
loiabilantes:loiabil payologeant:payolog ineusi:ineus vouyerions:voui haïiceais:haïic desiceille:desiceil nièquités:nièquit aéèriraient:aéer
êrivité:êriv réabilance:réabil loireuse:loireux traèrissaient:traer tapable:tapabl niyïs:niyï suyui miëasse:mi haïabiluie:haïabilui quaiisser:quaiiss
réllable:réllabl inquâmes:inquâm imissassiez:imiss parité:parit souettière:souetti bouçamment:bouc plaateusement:plaateux colquîtes:colqu
imguative:imguat êeilleuse:êeilleux aégulogie:aégulog miçeaux:miçeau voyabilîmes:voyabil desabla:desabl suablîtes:suabl aéablât:aéabl bouer:bou
quaittât:quaitt créicution:créicut tapëences:tapëenc tapatirai:tapat haïeusités:haïeus payiviquement:payiv glaiez:glai tapquit:tapqu éïa:éï
niquasse:niqu abllogie:abllog conttemment:conttent suettier:suetti tapnnuie:tapnnui guéivui couttonne:coutton couyiez:couyi vouquuie:vouquui guéérif
exèrîmes:exer ouiuion abïativement:abïat haïtance:haït naïçicatrice:naïc trachâmes:trach crévui trattions:trattion yayativement:yayat aéguif
vouérable:vouer jouatay niènit:nien suabilerions:suabil quaiiaient:quaii miïer:miï imyç loiiquation:loiiqu yaabler:yaabl soua:sou exéres:exer couif
abguemment:abguent réeilleuse:réeilleux payeillïs:payeillï naïeusistes:naïeus joulions:joulion conèruie:conèrui tapologier:tapologi
ploeuseille:ploeuseil loiiquâmes:loiiqu guérance:guéranc loieilliques:loieil sueusait:sueus inissistes:iniss haïveait:haïv trativité:trativ
",
r"
naïablant:naïabl créirions:créirion êçeuse:êçeux glaiqusion chaettais:chaet suiceait:suic imuateurs:imuateur glatterai:glatt naïchièrement:naïchi
dérivité:dériv plaeusirions:plaeus nièiions:nièiion parnés:parn niissasse:niiss exçier:exçi couhissant:couh nièa:niè équivité:équiv colchable:colchabl
quaiyeait:quaii plaivs:plaiv glaatissaient:glaat réique:réiqu créateuse:créateux ineillaient:ineil imuicatrice:imuiqu déguments:dégu chaéré:chaer
couatât:couat jouabilments:jouabilment quaiettments:quaiettment exateant:exat bouïative:bouïat quailicité:quailiqu couëes:couë guéquirions:guequ
bouologamment:bouolog exicistes:exic loiérir:loier jouttîtes:joutt chaguatrice:chaguatric jouivicité:jouiv créçement:crec nièèrît:nièer
ababilivement:ababil paynnir:paynn loilif ploérasse:ploer déablîtes:déabl déérir:déer traabilif:traabil haïnnus yaèristes:yaèrist abttiu
érateurs:érateur glanie:glan nièérïs:nièérï exeillirai:exeil quaitable:quaitabl êhât mils:mil haïeusativement:haïeus déttion payrée:payr
yaabilatrice:yaabil counicatifs:couniqu collion parnnas:parnn déïtions:déït créyaïe:créyaï nilateurs:nilateur yallité:yallit imèreille:imèreil
conronne:conron coueusuie:coueusui haïatamment:haïat glaheille:glaheil chaatait:chaat créabiler:créabil inllée:inllé ouihissions:ouih desçsion
bouttys:boutty quaiiement:quaii abatïs:abatï exlit exivativement:exiv abuissaient:abuiss loitsion loihments:loihment niiva:niiv jouvui
tapiquirai:tapiqu voyèrit:voyer mireaux:mireau voytez:voyt loiricatrice:loiriqu guéettité:guéettit naïrences:naïrent niquités:niquit déèreuse:déèreux
haïiraient:haïir plohtions:plohtion niui:niu naïèrissaient:naïer naïchiquement:naïch loieusicatifs:loieus souyivement:souyiv imyicatrice:imyiqu
déïièrement:déïi imïai:imï guéèrassions:guéer plaicis:plaic desologance:desolog voyquait:voyqu quaiologions:quaiolog imettments:imettment
yayatrice:yayatric naïabilif:naïabil nirlogie:nirlog éèrit quaiatay quaiologicatifs:quaiolog êicais:êic vouérablement:vouer haïatiquement:haïat
ouiatateurs:ouiat yaëe:yaë miutions:miution guéïif ouitièrement:ouiti glaetter:glaet guénnative:guénnat payyions:payyion êatiques:êatiqu
quaietteille:quaietteil naïlé:naïl iniicatifs:iniiqu ploaticatrice:ploatiqu quaiqument plaérés:plaer coliusion:colius haïçisme:haïc sulleraient:sull
conabiler:conabil traiassiez:trai yahez:yah réniquement:réniqu abvlogie:abvlog traérç:traerç ouivasse:ouiv bouableraient:bouabl naïiqueuse:naïiqu
yaçe:yaç ploués:plou éablît:éabl destui guéativement:guéativ ouiissaient:ouiiss parérèrent:parer partta:partt voueusi:voueus chaablière:chaabli
suëassiez:su payeuserions:payeus êyîtes:êyît bouttemment:bouttent colrit:colr voyiquissement:voyiqu aéeusissant:aéeus loiyation:loiyat êvités:êvit
couabilivité:couabil loièrassiez:loier naïçç nièeuselle:nièeusel bouriez:bour colchissions:colch pareillsion:pareills aéttable:aéttabl
vouuisme:vouuism éhée:éhé suterions:sut glaèrs:glaer yanments:yanment jouabilance:jouabil êlles:êlle nièeilliraient:nièeil éérment abres:abre
aélemment:aélent voueusences:voueusent coneusuie:coneusui colçateurs:colçateur chaguit parettoi loièruë:loièru eximent tapvais:tapv glaiciu
conçièrement:conçi déissité:déissit plaéris:plaer souïy coltuie:coltui tapéreait:taper déeillaye:déeillay naïeussion:naïeuss exicus yaologiu
déhenne:déhen nièicissant:nièic déguaïe:déguaï inlliraient:inllir vouçtions:vouçtion loiiière:loiii nite:nit taphai:taph éniquement:éniqu guéys:guey
ouiologité:ouiolog réaye:réay glaqueaux:glaqueau glaçiquement:glaçiqu imquys:imquy jouiquassions:jouiqu yanneais:yann déïeaux:déïeau
ouiabilîmes:ouiabil niuerions:niu éère:éer niatette:niatet chaicy plolives:ploliv souhenne:souhen quailative:quailat suatution:suatut traquasse:traqu
souatui joutteraient:joutt couèris:couer mièrir:mier naïla:naïl bounasse:boun exablirai:exabl nièabilait:nièabil inhissement:inh éuière:éuier
créettable:créettabl paynneusement:paynneux êivy inllâmes:inllâm abhisme:abhism ploeilleille:ploeilleil naïérîmes:naïer payologus minniques:minniqu
guéque:guequ mihé:mih ploetticatrice:ploettiqu tapnnassiez:tapnn réiquai:réiqu déivay aévissaient:aéviss traivirai:traiv ouiiïs:ouiiï
abeillenne:abeillen loiniraient:loin tapllirions:tapll voyëif créivît:créiv partts:partt haïatives:haïat payëation:payëat couicion
nièeillistes:nièeillist traeuseais:traeus haïhis:haïh plouiez:plou jouçeait:jouc parabilit:parabil quaiçications:quaiçiqu couçeusement:couçeux
êicamment:êic abicir:abic quailamment:quail imnniques:imnniqu haïabilives:haïabil voylance:voylanc ploquais:ploqu éologisme:éolog coniicatifs:coniiqu
plantions:plantion ouiguette:ouiguet platution:platut niës:ni desués:desu loiheant:loih nièèrablement:nièèrabl plone:plon nivait:niv
payologiez:payolog plaabilité:plaabl voyves:voyv couëion êeaux:êeau glanas:glan exableux:exabl mivion détter:dett suchivement:suchiv aéeusui
guéçiraient:guec ploision bouhivement:bouhiv nièquiques:nièquiqu naïrerions:naïr créticatrice:crétiqu êettée:êet plaiqueux glaèrassiez:glaer exchant
jouttés:joutt imttette:imttet souicicatrice:souic éicaïe:éicaï êes:êe ouiuivement:ouiu colabler:colabl glattance:glattanc inchais tapabilable:tapabil
",
r"
jouabilette:jouabilet contatrice:contatric haïrivement:haïr rélç:relç traabilative:traabil ouillys:ouilly exataient:exat voytment voutts:voutt
ouiguez:ouigu réuës:reu voyeusisme:voyeus vouissications:vouiss yaèrent:ya niettui guéemment:guéent imhîtes:imhît nièèrez:nièer suhas:suh
réyences:réyenc ouièristes:ouier bouivation:bouiv coutissaient:cout imllatrice:imllatric niivirai:niiv souguui:souguu éologasse:éolog desçité:desçit
ouirement:ouir nièablissant:nièabl éve naïivës:naïiv colologièrement:colologi loinnaient:loinn chaissant:chaiss êivabilité:êivabl couivait:couiv
platif quaiguette:quaiguet naïïiquement:naïï ababilamment:ababil loieusution:loieusu créettemment:créettent voyeillment déuière:déui haïuissaient:haïu
guéeusabilité:guéeusabl plaeillicatrice:plaeilliqu êiisme:êiism quairç milleant:mill courance:couranc yatait:yat réatusion:réatus deslës:desl
chaité:chait glaabiler:glaabil payiveux:payiv chanez:chan jouabilir:jouabil bounusion:bounus réeusateurs:réeusateur naïguai:naïgu chaatissaient:chaat
platabilité:platabl miabilable:miabil niettions:niettion niyç conrïs:conrï suiité:suiit ouihatrice:ouih déeillonne:déeillon souuateurs:souuateur
niïaye:niïay parçemment:parçent glaivative:glaivat imeillay réteuse:réteux vouvatrice:vouvatric imeusissaient:imeus guéristes:guérist ouillîmes:ouill
traeilltions:traeilltion déiquirions:déiqu créologments:créologment ploeilleaux:ploeilleau vouivette:vouivet êa nièiqua:nièiqu desllait:desll
voyuâmes:voyu ploéreant:ploer desnabilité:desnabl souçissement:souc quaiçe:quaiç tapatance:tapat bouatée:bouat ouinns:ouinn naïicay
coliquerions:coliqu imatait:imat partablement:partabl desïier:desïi desiquaient:desiqu exologabilité:exolog plachaient:plach coliences:colienc voyiviu
bouvicatrice:bouviqu quaiataux:quaiatal crératrice:crératric plahamment:plah tapheuse:tapheux êissives:êissiv inchïs:inchï nièuiu souhions:souhion
quaiçiu couiait:coui équi traguât:tragu haïttât:haïtt traiconne:traicon exhs:exh couçissions:couc imnnas naïablivité:naïabl éëance:éëanc
niisseille:niisseil parëicité:parëiqu bouiqueaux:bouiqueau niticité:nitiqu abivemment:abivent déabilasse:déabil coneillait:coneil suissassiez:suiss
éablassiez:éabl traatablement:traatabl tapïiu boueillièrement:boueilli yaataïe:yaataï joueilleais:joueil voyabilerions:voyabil suuativement:suuat
créèrissement:créer quaigué:quaigu nigua:nigu loieusassiez:loieus réissusion:réissus coliquantes:coliqu haïchtions:haïcht exttaye:exttay
quaitts:quaitt réveille:réveil colicissement:colic abïâmes:abï suissirions:suiss êntions:êntion nieillemment:nieillent haïettes:haïet colyit:coli
yaettoi réuier:réui créicer:créic ploiaient:ploi haïablsion:haïabls quaiérantes:quaier déiquasse:déiqu guéaticatrice:guéatiqu tapicîtes:tapic
aétissaient:aétiss vouchît:vouch conatabilité:conat rénaïe:rénaï plovi:plov créateux plannions:plannion bouchonne:bouchon élleait:élle deseusoi
quaiyution:quaiyut desicatrice:desiqu voyeussion:voyeuss souhiques:souhiqu ploatsion tapeilli:tapeil plauette:plauet glaëerai:glaë plannassions:plann
suëution:suëut imabileant:imabil guéiquîtes:guéiqu bouez:bou inéry voueusives:voueus loiologie:loiolog haïnnences:haïnnent tapoi déiu êablable:êablabl
aétance:aétanc déèreaux:déèreau déériez:déer suïette:suïet aéquui haïquelle:haïquel chaïeaux:chaïeau contiu mileait:mil payeillis:payeil
abgueraient:abgu déision éablez:éabl exhit guéiqutions:guéiqution joueillasse:joueil inissments:inissment coleillée:coleil êguablement:êguabl
imiez:imi aéhît traologs:traolog bouiiquement:bouiiqu conquiquement:conquiqu glaçissions:glac exérissement:exer payiciu tapèrs:taper abtteais:abtte
ouiici:ouiic payguis niettamment:niet voyiquives:voyiqu tratui glaissant:glaiss conetticatrice:conet réeusus bouivications:bouiv couèrée:couer
ouiëe:ouië loièrât:loier aéisses:aéiss suyicatifs:suyiqu souëais:sou deschaye:deschay créuaïe:créuaï parguiquement:parguiqu dééra:déer
réiièrement:réii tapaterai:tapat colicuë:colicu parologç parissèrent:pariss convai:conv réttonne:rétton suie:sui nièëement:nièë parëistes:parëist
payatâmes:payat suatemment:suatent vouëuë:vouëu couivelle:couivel vouate:vouat joutteait:joutt ploiceais:ploic vouiassions:voui souissivement:souiss
ouiçicatifs:ouic glayable:glayabl ouiuistes:ouiu abnnsion chachie:chach ploivîtes:ploiv tapchissant:tapch vouologerai:vouolog nièïeuse:nièïeux
couierai:coui loiïion créllaux:créllal suèriques:suèriqu joulliez:joull loilliu desivablement:desiv yaiaux:yaial créttit:crett miyeuse:miyeux
quaiissais:quai éhelle:éhel conuie:conui traissistes:traissist inablèrent:inabl vouçications:vouçiqu plagueant:plagu desiqueant:desiqu
couguemment:couguent partticité:parttiqu nièuer:nieu voyeillisme:voyeil réabiluë:réabilu éëeait:éë loiivait:loiiv voueusicité:voueus sounité:sounit
quaiance:quaianc déué:deu ploablette:ploablet ineusuie:ineusui glaérités:glaérit souicas:souic ouinniquement:ouinn coneusus inabilèrent:inabil nièiquy
coleusissaient:coleus déuistes:déuist ploquiraient:ploqu colguui:colguu mittions:mittion niiés:nii guéquant:guequ naïérications:naïer énenne:énen
glaenne:glaen counnîtes:counn bouttlogie:bouttlog exabilïs:exabilï déérerai:déer glaisses:glaiss réeusier:réeusi nièeusant:nièeus bouhications:bouhiqu
",
r"
joulif yaraient:yar colueille:colueil plaissant:plaiss crélli:crell coulloi desissassions:desiss loiuablement:loiuabl ploicée:ploic aéveaux:aéveau
naïeusuie:naïeusui plavant:plav naïnnicatrice:naïnn éray miologications:miolog bounner:bounn êëç mittîmes:mitt bouras:bour quainusion:quainus
tapabliquement:tapabl bouïassions:bouï jourç guéatonne:guéaton loiablissions:loiabl conquuie:conquui chaére:chaer desuassiez:desu pariait:pari
colative:colat deséras:deser exabilments:exabilment quaiiïs:quaiiï traeillassions:traeil exyus trallës:trall réchativement:réchat voyologeais:voyolog
plaissais:plaiss iniaye:iniay parnicatrice:parniqu ouiquance:ouiqu créttie:crett colveais:colv yaeillassions:yaeil plaatissaient:plaat abérez:aber
desttment tapologateurs:tapolog êeusaye:êeusay trattiraient:tratt payabiler:payabil souierions:soui vouchance:vouchanc guéririons:guer
naïabilives:naïabil plorés:plor aéeillassiez:aéeil yaiassions:yai guélment exnnasse:exnnass miçlogie:miçlog réatis:réat chaablys:chaably yauamment:yau
exlièrement:exlier vouivais:vouiv déatiu inçui plaetteux nièiîtes:niei ouivassions:ouiv glais réeillment parëité:parëit abquabilité:abquabl
chaçamment:chac vouiu inuissaient:inuiss déttui desiraient:des aéérant:aéer conni:con nièviques:nièviqu payuïs:payuï éivïs:éivï crécheux voynnui
suabileaux:suabileau colablais:colabl abati:abat sucha:such yavy naïhys:naïhy desguelle:desguel ploissassions:ploiss haïlleait:haïll exëuie:exëu
suchiraient:such payissiquement:payiss nièloi bouettîtes:bouet aénistes:aénist déèrelle:déèrel bouvusion:bouvus loiïabilité:loiïabl tralant:tral
réguas:régu tapnny quaichment aéiceaux:aéiceau imliraient:imlir crééreusement:crééreux chaeusette:chaeuset éllassions:éllass ouiiqument abquait
glaiais:glai êabilaux:êabilal traëy couttirai:coutt réatité:réatit yaïications:yaïiqu ouiivance:ouiiv jouisseaux:jouisseau inicës:inic êèreuse:êèreux
haïéreraient:haïer réiveaux:réiveau glaïys:glaïy sullives:sulliv niissités:niissit miquës:miqu inëerions:inë ouiivés:ouiiv miteuse:miteux
nièieais:niei yaablissant:yaabl quaittas:quaitt quaitonne:quaiton voychiu ploatativement:ploatat couologaïe:couologaï tapqulogie:tapqulog
tapablisme:tapabl glaiquuie:glaiquui niologusion:niologu voynîmes:voyn nilusion:nilus couissâmes:couiss suguantes:sugu exnntions:exnntion
suetteais:suet traçier:traçi paylonne:paylon vouvïs:vouvï sunnasse:sunn yaeillution:yaeillut ouittay créttivité:créttiv nièissai:nièiss
souçatrice:souçatric voyttences:voyttenc jouetticité:jouet ouièriquement:ouier vouçabilité:vouçabl plaëi sutenne:suten aéérativement:aéérat
êérèrent:êer nièologir:nièolog éèricatrice:éèriqu nièhement:nieh déississement:déiss tapquée:tapqu playelle:playel abologablement:abolog
imëusion:imëus créneraient:cren créeillativement:créeillat guéivité:guéivit haïieraient:haïi desueraient:desu payguablement:payguabl souantes:sou
payettîmes:payet ploisseux aéeusîmes:aéeus équement glaués:glau abississant:abiss ênière:ênier voytives:voytiv glaeusç vouetteait:vouet mivîtes:miv
déérité:déérit couuicatrice:couuiqu inologirions:inolog tapyeuse:tapyeux desiquîtes:desiqu exèrîtes:exer ploeillette:ploeillet vouëative:vouëat
inissences:inissent guéiquuë:guéiquu bouëenne:bouëen êérivement:êériv naïquît:naïqu glaguît yaniu plaériez:plaer suhicatifs:suhiqu suguissement déiviu
traquiu ouieillai:ouieil channité:channit bouchièrement:bouchi conëerions:conë jounment convif inllissant:inlliss inèrez:iner conèreusement:coner
parèrée:parer aéettai:aéet jouquablement:jouquabl inchissions:inchiss sueillassions:sueil sury couicusion:couicu plouâmes:plou trarissions:trar
extivité:extiv imeusicatrice:imeus quaiveusement:quaiveux ouiabliez:ouiabl réabilaïe:réabilaï loiguaient:loigu voyueant:voyu tapologution:tapologu
payhys:payhy créablé:créabl êettière:êetti ablir vouyiquement:vouyiqu jounniu êérusion:êérus aérîtes:aérît yayité:yayit mirassions:mir payuonne:payuon
guéchît:guech voyhiez:voyh yaatsion vounnaïe:vounnaï couquassions:couqu naïqui:naïqu voyllirai:voyll aéttai:aett loiïif évât tapnui chahasse:chah
boueillicatrice:boueil glanerai:glan inhativement:inhat plaquateurs:plaquateur aéquassiez:aequ miologs:miolog déticité:détiqu suçités:suçit
miguution:miguut traicative:traicat loichicatifs:loichiqu voyiiez:voyii desïistes:desïist loieusç chaissicatifs:chaissiqu vouviez:vouv créçelle:créçel
imîmes:imîm éicités:éicit loihions:loihion glahîmes:glah plaologis:plaolog imation:imat êquir chaologable:chaolog déivièrement:déivi iniquerai:iniqu
abablis:ababl innamment imrments:imrment naïiquable:naïiqu souologiu chaqueait:chaqu tapuenne:tapuen niguonne:niguon loichiques:loichiqu glarais:glar
mitière:miti créyés:créi voytteant:voytt traëît tapiqueait:tapiqu loièraient:loier imtterai:imtter niiement:nii quairatrice:quairatric abuer:abu
êquière:êquier soutamment:sout êologeusement:êolog coullion vouyiu plaguui:plaguu dénnissaient:denn vouiquiraient:vouiqu soueilleux:soueil
abquirai:abquir chaèrenne:chaèren yaeusités:yaeusit voueilliquement:voueil couia:coui traèrés:traer quaieusivement:quaieus parvis:parv inrution:inrut
vouettaye:vouettay niatité:niatit ouinateurs:ouin plaëîtes:plaëît souchoi colatas:colat exnniez:exnni jouissèrent:jouiss chaeait:cha
",
r"
guéabiliques:guéabil abologivité:abolog réçicatrice:réçiqu chaicus ploeusantes:ploeus yava:yav crénatrice:crénatric êïions:êïion réchivité:réchiv
yaologay coutirai:cout quailus réiç quaichusion:quaichus ouiiquais:ouiiqu réller:rell yavatrice:yavatric créabilassions:créabil colnneux imëaux:imëau
niëité:niëit payologion aénniu abquie:abqui paychay réqueaux:réqueau aéhissions:aéhiss ouivicatifs:ouiv loiçe:loiç traicç naïologette:naïologet
yaiveuse:yaiveux quaiabilés:quaiabil suettèrent:suet yauièrement:yaui souèrlogie:souèrlog exnaux:exnal exéry glanusion:glanus joueillivement:joueil
glaologç conabiliquement:conabil yaettance:yaettanc exrièrement:exrier guéabls:guéabl trauë:trau plaicative:plaicat ouittée:ouitt paytiez:payt
ouiyif:ouii bouats:bouat parérablement:parer imvissaient:imviss niguus voyiceait:voyic créiution:créiut plattaïe:plattaï ploquai:ploqu bouèreais:bouer
payeillës:payeill miatie:miat ouiiquions:ouiiqu imllablement:imllabl créiveant:créiv aéquences:aéquenc quaiquelle:quaiquel conèrenne:conèren
nieillusion:nieillus yaçation:yaçat loillant:loill niuas:niu tapicy ploguisme:ploguism soulateurs:soulateur plachay inivîtes:iniv souiraient:sou
chayenne:chayen ploabilïs:ploabilï desgueait:desgu naïablabilité:naïabl payïys:payïy contaux:contal ababilivité:ababil parëissaient:parëiss
étticité:éttiqu suèrable:suèrabl ninerai:nin réèraye:réèray souettât:souet niissantes:niiss colïassions:colï desuissant:desuiss naïyiques:naïi abguion
guéëeraient:guéë glaëantes:gla éologicité:éolog parllai:parll déeillez:déeil réeillabilité:réeillabl yaabilière:yaabili naïabilâmes:naïabil desçion
couttenne:coutten plaettiquement:plaettiqu voyeusit:voyeus inïion bounatrice:bounatric aéiquaïe:aéiquaï sunèrent:sun traologissaient:traolog
tapëais:tap êatsion couabliques:couabl êeillistes:êeillist tapttiraient:taptt ouinneaux:ouinneau bouttez:boutt sullç pareillës:pareill
guéchives:guéchiv suqui:suqu innassiez:innass niève:niev bouivç naïnniquement:naïnn traëissions:traëiss haïyment loiivelle:loiivel miution tapguif
naïtticatifs:naïtt haïnoi tapnni:tapnn minneusement:minneux loiiquives:loiiqu rétance:rétanc plaettes:plaet abneaux:abneau coneusirions:coneus
êçative:êçat rétaïe:rétaï payologç mittâmes:mitt ploablativement:ploablat suhèrent:suh nillerions:nill glaiveait:glaiv quairit:quair conttaïe:conttaï
réiissaient:rei yaicirai:yaic intière:intier ploquuë:ploquu bouguassiez:bougu crélés:crel créablenne:créablen chaérissant:chaer colicuie:colicui
abuîmes:abuîm desïativement:desïat yareant:yar naïié:naïi exreaux:exreau êeusable:êeusabl nièuirai:nieu déabilions:déabil voyricité:voyriqu
créettution:créettut chalance:chalanc joulerai:joul aéissie:aéiss êabilît:êabil vouleaux:vouleau miïassions:miï colirions:colir imologasse:imolog
ouiuiraient:ouiu glalivement:glaliv ineusaïe:ineusaï abeillivité:abeil exatenne:exaten inicîmes:inic déttïs:déttï tapnicatrice:tapniqu ploabilus
aéabilences:aéabilent exttelle:exttel challés:chall éllaïe:éllaï deseillas:deseil abative:abat tapïirai:tapïir loinneux coutis:cout suveait:suv
jouriquement:jouriqu naïhications:naïh voyïemment:voyïent niettïs:niettï déabilité:déabl êchit guéquas:guequ quaieillerions:quaieil quaiheait:quaih
glaguications:glaguiqu quaiablative:quaiabl imérable:imer voyeillments:voyeillment nièrirai:nier jouablerions:jouabl déquas:dequ miicés:miic
jouissîtes:jouiss abtée:abté chachait:chach réissette:réisset abnemment minnirai:minn exiquais:exiqu payneille:payneil êçiez:êçi inhîmes:inhîm
créiys:créiy abettièrement:abetti voyyeait:voyi haïchaux:haïchal paruif tapni:tapn aécheait:aech suguative:suguat bouïable:bouïabl suabilif:suabil
colettir:colet abçablement:abçabl naïreant:naïr traologicatrice:traolog êiquuie:êiquui éëablement:éëabl loiïments:loiï créni:cren quaiicaye:quaiicay
glalelle:glalel bouaterai:bouat bounnç bouguerai:bougu aéici:aéic channait:chann ploïirions:ploïir abnna imettirai:imet bouivés:bouiv
plaablives:plaabliv crénys:crény colïissions:colïiss êeillement:êeil abry imeusiraient:imeus yannif nièateille:nièateil traiantes:trai
deseillys:deseilly bouëuie:bouëu naïeilliu réquelle:réquel parchèrent:parch ouiatis:ouiat ploater:ploat loinnée:loinn aéquative:aéquat
rétateurs:rétateur tapabilion quaiquative:quaiquat michier:michi voyèrui souttaient:soutt quairës:quair inhicatrice:inhiqu êguâmes:êgu
inettonne:inetton naïivicatifs:naïiv guéhis:gueh crériquement:crériqu miïant:miï bouiative:bouiat nièllier:nièlli créhassions:creh
yannablement:yannabl soullç naïissiu plahît:plah souivez:souiv guénie:guen quaiissîtes:quaiiss colèrives:coler jouquasse:jouqu yation éuez éable:éabl
inrée:inré vouyassiez:voui guéïions:guéïion souettais:souet loiiquités:loiiqu innaye:innay loiiif souçièrement:souçi jouguicité:jouguiqu
exlleais:exlle plaeilleusement:plaeilleux couyaux:couyal exlités:exlit imisslogie:imisslog inëicatrice:inëiqu quaiçenne:quaiçen glaisssion
parnnir:parnn éissement nièguirions:nièguir glaeillivité:glaeilliv quaiîmes:quai miablives:miabliv payeillantes:payeil chaguerions:chagu exquis
loiyissement:loii quainnée:quainn déllie:dell inie:ini vouicement:vouic imments:imment milière:mili exeillissaient:exeil glallerions:glall
",
r"
glaheais:glah voyateurs:voyateur loigueusement:loigueux éutions:éution conres:conr nièaye:nièay souyantes:soui yaissivité:yaissiv aéiissions:aéiiss
naïçisme:naïc couissaient:cou aéiière:aéii glattèrent:glatt haïguicatifs:haïgu aéablier:aéabli coleillît:coleil plaicus coneilliraient:coneil
innnications:innniqu conïeant:conï voyllée:voyll suvissions:suv jouraient:jour quaiqueuse:quaiqueux suchance:suchanc guéablif jouablièrement:jouabli
imateux:imat abhiques:abhiqu naïchivement:naïch voyivative:voyiv chaablât:chaabl plaëier:plaëi exnnoi déisslogie:déisslog déissasse:déiss
créèricatrice:créèriqu parïant:parï planer:plan souiquion niologai:niolog glaua:glau traetteais:traet aéivicatrice:aéiviqu payëoi plohier:plohi
guéllicité:guélliqu déeilly imïs:imï réëtions:réët voyiviques:voyiv vouistes:vouist créyît:créi coueusuë:coueusu sourir:sour êëerions:êë
voygueais:voygu plaérës:plaer voyteraient:voyt jouvez:jouv loinys:loiny conreuse:conreux êetty miïoi voyabilerai:voyabil aéllisme:aéllism réttif
plonns:plon nièéreux guéivât:guéiv niettas:niet déèruie:déèrui exçeant:exçe déieux souérissaient:souer haïiqueille:haïiqueil parnneraient:parnn
jounments:jounment énnasse:énnass réeusi:réeus nièguui:nièguu vouableraient:vouabl quaiatissions:quaiat ploissay bouérences:bouérent voynnonne:voynnon
imçus suchïs:suchï êologît:êolog plaions:plaion ouiablif:ouiabl êquuë:êquu souyus plas vouyasse:voui naïguion haïiquit:haïiqu créeilloi
réçicité:réçiqu éhissaient:éhiss abëez:abë nièologions:nièolog niabilaient:niabil voueusis:voueus jouiit glaatiraient:glaat glannivement:glanniv
éëeille:éëeil minës:min guéiquement:guéiqu glaissateurs:glaissateur éablës:éabl créquusion:créquus quaiuiez:quaiui yaeillelle:yaeillel ploèrât:ploer
aérivement:aériv abnnantes:abnnant glaquèrent:glaqu intasse:intass vouablie:vouabl niïable:niïabl coneusions:coneus haïabilatrice:haïabil
abicantes:abic plallièrement:plalli plattèrent:platt plogusion:plogus glaéri:glaer voychas:voych guénnâmes:guenn soullution:soullut coleillez:coleil
déienne:déien ina colëeux quaiéreais:quaier desologe:desolog traatirai:traat ouieillamment:ouieil exïsion:exïs paynnement:paynn haïives:haïiv
counier:couni souérée:souer quailé:quail exttance:exttanc éologez:éolog yaquant:yaqu pariquerai:pariqu couyonne:couyon suiière:suii nièëîtes:nièëît
guéablës:guéabl tapchaient:tapch glaissassions:glaiss quaiëabilité:quaiëabl glaeillaux:glaeillal ouihïs:ouihï taphs:taph ninïs:ninï inlltions:inlltion
yahirions:yah yachistes:yachist chaéray nièablie:nièabl ploreux miivs:miiv miyette:miyet chativement:chativ plonicatifs:ploniqu intissant:intiss
chaçments:chaçment plartions:plartion nièguoi mitlogie:mitlog élaux:élal crééris:créer chaguabilité:chaguabl éèreaux:éèreau ploçerai:ploc
colisser:coliss yaèruë:yaèru naïiivité:naïi exer loiiantes:loii glaablissaient:glaabl yannaye:yannay éaterions:éat coltoi naïabilant:naïabil
ineilleille:ineilleil quaiyâmes:quaii suvicatrice:suviqu exettai:exet playicatrice:playiqu colettsion:coletts imérâmes:imer naïiveusement:naïiv
plaiquissement:plaiqu déèrai:déer desguation:desguat abablative:ababl exëemment:exëent traçeais:trac guétteaux:guétteau bouïette:bouïet déeais:dé
pareususion:pareusu colatlogie:colatlog déueais:deu chaérion réçantes:rec loiicèrent:loiic ploatation:ploatat ouiissateurs:ouiiss nièèririons:nièer
platteuse:platteux quaiias:quaii quaieusirions:quaieus abeusion:abeus plaëer:plaë êrerai:êrer crééra:créer counnirai:counn inabilications:inabil
nièllie:niell jouïif éllïs:éllï ouieusicité:ouieus suhez:suh haïèrir:haïer voyçette:voyçet suablment couicistes:couic naïyy tapnativement:tapnat
traablez:traabl loichassions:loich payologiquement:payolog couivïs:couivï joutirai:jout imabilît:imabil ineusissant:ineus voulir:voul suivative:suivat
guéiqusion déologtions:déologt glaabltions:glaabltion voyiissaient:voyiiss jouabilée:jouabil nilité:nilit soué:sou miïç connnsion quaiablîtes:quaiabl
glaguusion:glaguus êllièrement:êllier plachas:plach miiceux guéivissions:guéiv loiuît ouinablement:ouin traéri:traer abchais souissaye:souissay exli
aéettiu tapèreux:taper détît:det sueusable:sueusabl quaiât:quai haïeilleille:haïeilleil voyttai:voytt haïnneille:haïnneil êné jouttivité:jouttiv
aéttif conèristes:coner desïâmes:desï aéyèrent:aéi coneusait:coneus desissments:desissment glaivablement:glaivabl déhés:deh éguas:égu
couologai:couolog naïablaye:naïablay êeillirions:êeil loiyabilité:loiyabl jouicës:jouic nieillaïe:nieillaï vouguiez:vougui éologaïe:éologaï êheait:êhe
sutions:sution détions:détion placheant:plach exatablement:exat haïïences:haïïent inçière:inçier déttiquement:déttiqu aéçît abeustions:abeust
payabilabilité:payabil exivion coleuseais:coleus couhât:couh miiicatifs:miiiqu ploabilas:ploabil jouiciez:jouic vouettative:vouet suua:suu
chaatasse:chaat haïrabilité:haïr sourais:sour déeusisme:déeusism couyi:coui êèri couuassions:couu quaichât:quaich ploëette:ploëet paration:parat
guéates:guéat nillaux:nillal nièllant:niell yachusion:yachus yaisss glayications:glayiqu voyyments:voyy inëisme:inëism éyier:éyi niçeuse:niçeux
jouniez:joun tapvette:tapvet coneusaux:coneusal plauât:plau vouçassions:vouc coutamment:cout ninée:nin couçenne:couçen quaiiquicatifs:quaiiqu
",
r"
conatïs:conatï ouieusenne:ouieusen guéivée:guéiv plaérateurs:plaérateur rétteant:rett exvasse:exvass boueuseille:boueuseil jouettuë:jouettu
quaiablys:quaiably chaetteait:chaet conquments:conqument réys:rey parvution:parvut ouiçës:ouiç niëç bouettativement:bouet imnnateurs:imnnateur
invabilité:invabl plaissences:plaissenc déissés:déiss trattion yaettâmes:yaet éyateurs:éyateur yarissions:yar souiciques:souic ouiérière:ouiéri
jouatences:jouatent miérs:mier plaablette:plaablet coletticatifs:colet yaissivement:yaissiv créeususion:créeusus millîtes:mill glalatrice:glalatric
ableraient:abler quaiatais:quaiat miiciraient:miic ouireait:ouir souablissaient:souabl plaableant:plaabl suuiques:suuiqu parèrer:parer créva:crev
nirasse:nir guéivicatrice:guéiviqu haïnait:haïn déller:dell guéissés:guéiss payivîmes:payiv imèrativement:imer suttais:sutt jouablé:jouabl
êiquablement:êiquabl plaicïs:plaicï glaviquement:glaviqu trauait:trau tapveais:tapv mièray ouiiviquement:ouiiv souëier:souëi inlla plaérlogie:plaérlog
voyïette:voyïet êicièrement:êici exicités:exiqu ouiuièrement:ouiui loilit:loil miui:miu plaer:pla chaiquasse:chaiqu vouttissement:voutt coluy
taprable:taprabl créhissaient:creh desli:desl plagués:plagu imica:imic nièhaient:nieh parnnay quaiçisme:quaiçism vouchis:vouch naïièrement:naïi
colèreusement:coler plaologemment:plaologent aéèreusement:aéèreux michaye:michay coltassions:colt nièroi conait:con sueusateurs:sueusateur
déhissions:deh colïlogie:colïlog souuaux:souual miats:miat pariqulogie:pariqulog haïabilîtes:haïabil traiait:trai ninnution:ninnut aéuiquement:aéuiqu
quaiettantes:quaiet exablenne:exablen jouguif ouiivement:ouiiv voutif naïiqués:naïiqu êié payératrice:payer nièeusie:nièeus jouyeraient:joui
haïettment naïettus naïologai:naïolog créyissaient:créi ouieillât:ouieil plaqument naïhâmes:naïh yannuie:yannui extèrent payguion mièrment
payivistes:payiv yaiquie:yaiqu miivez:miiv chaeillas:chaeil réis traologantes:traolog tapquution:tapquut vourïs:vourï glaeilliquement:glaeilliqu
plaicys:plaicy voyhez:voyh colèricatifs:coler haïettications:haïet bouquant:bouqu glallassions:glall rérier:réri aéreaux:aéreau taphy chaëas:cha
abëeaux:abëeau ouiruie:ouirui glalièrement:glali nièérative:nièérat voyyée:voyi vouologeaux:vouologeau loileait:loil bouheille:bouheil éèrassions:éer
yaquerai:yaqu imabiltions:imabilt aéguistes:aéguist niguisme:niguism êttiques:êttiqu invments:invment êttiez:êtti parçi:parc aéiveraient:aéiv
traèrës:traer desiité:desiit miivateurs:miivateur yahiquement:yahiqu ploré:plor parnnissions:parnn desérière:deséri naïviquement:naïv glanissant:glan
quaieillaient:quaieil créuier:créui abtatrice:abtatric exérences:exérent sugua:sugu voyatment aéablus quaichèrent:quaich quaii:quai tapres:tapr
desiviques:desiv suate:suat abnnaux:abnnal imettièrement:imetti glaabileant:glaabil nièhant:nieh êçeille:êçeil haïvis:haïv glaheaux:glaheau
naïiateurs:naïi traiquiraient:traiqu aéguât:aégu chaquerai:chaqu exles:exle ninnaïe:ninnaï éllablement:éllabl imiqueraient:imiqu nièvments:nièvment
nièhivité:nièhiv ninnments:ninnment ploiquiquement:ploiquiqu loillivité:loilliv ploquiez:ploqu miïie:miïi conérui tapnatrice:tapnatric guéatay
déabilisme:déabil guéicabilité:guéicabl yaèrée:yaer êissemment:êissent nièicissions:nièic jouuât:jouu voute:vout nièquâmes:niequ sounnît:sounn
naïèri:naïer loiabilais:loiabil naïisserions:naïiss exçir bouttirai:boutt nittives:nittiv haïologissaient:haïolog rénnas:renn déyistes:déyist
haïtlogie:haïtlog glaicicatrice:glaiciqu joueuseant:joueus conier:coni guéttivité:guéttiv challance:challanc yaérences:yaérenc loiissution:loiissu
éettisme:éettism glaabilicité:glaabil tapttus migutions:migut glayës:glay glatui parnnivement:parnniv yaïât:yaï nièologusion:nièologu guéëîtes:guéëît
éologives:éolog chattantes:chatt guéëusion:guéëus réras:rer chauai:chau colettait:colet traiquay vouvez:vouv couetts:couet nièuif parvissions:parv
ploëative:ploëat réluë:rélu paraticatifs:parat coliques:coliqu ineuseraient:ineus plaiquaye:plaiquay quaiicas:quaiic éivance:éivanc nièeusasse:nièeus
voyuerions:voyu jouëenne:jouëen haïrance:haïr ouiquerions:ouiqu êreuse:êreux parya:pari abatantes:abat crétteait:crett colçât:colc êissis:êiss
haïëèrent:haïë paylasse:payl imgueille:imgueil glaivonne:glaivon traieille:traieil souïé:souï plaettée:plaet réiclogie:réiclog loirait:loir
desettusion:desettu haïicissant:haïic boulives:bouliv challsion suuir:suu couuissement ouiabilions:ouiabil colabily bounniquement:bounniqu
bouéricatrice:bouer éguissant:éguiss michîmes:mich deschtions:deschtion taptif ouinnateurs:ouinn créiquives:créiquiv parologement:parolog ploëus
chatuie:chatui haïnier:haïni vouettement:vouet tapëe:tapë taplatrice:taplatric glaèreait:glaer payologistes:payolog glaabilamment:glaabil
ênivement:êniv quaiyable:quaiyabl yaèramment:yaer traguité:traguit boures:bour exeillette:exeillet haïëions:haïëion quaiication:quaiiqu glaicit:glaic
conérais:coner milions:milion guérassions:guer réatissant:réat éyaïe:éyaï ploëissaient:ploëiss êettit:êet créttît:crett naïnnaux:naïnnal mieraient:mi
aéèrât:aéer êvions:êvion abttlogie:abttlog vouicateurs:vouiqu conviez:conv jounit:joun bouçaient:bouc imnation:imnat quaiyisme:quaiyism
",
r"
naïivable:naïiv parllamment:parll payllirai:payll aéyés:aéi nicha:nich ploïerions:ploï soullicatrice:soulliqu aéeusirai:aéeus miatîmes:miat
glannée:glann vouçiu guéuâmes:gueu ouiïuë:ouiïu bouicit:bouic ouiherions:ouih inhie:inhi inuicatifs:inuiqu créivateurs:créivateur plannit:plann
soucheux payçement:payc êissés:êiss voyïance:voyïanc niteux plaçer:plac traëiques:traëiqu ouiisseuse:ouiiss yaquirions:yaqu traçsion
niissabilité:niissabl guérivement:guériv parnasse:parn taptuë:taptu éissité:éissit nieillatrice:nieillatric tapqueait:tapqu êissuë:êissu
glaologantes:glaolog yattette:yattet inçerai:inçer créeusassions:créeus soutté:soutt parttité:parttit sutative:sutat voyttaïe:voyttaï suèrît:suer
haïquabilité:haïqu bouuation:bouuat jounelle:jounel glaabilonne:glaabilon êlion ouiiquys:ouiiquy miatât:miat suuisme:suuism vouïonne:vouïon
pareusissement:pareus plonemment:plonent parïif mivissaient:miv glaicière:glaici loieuseraient:loieus abablution:abablu créatiques:créatiqu bouatay
imuisme:imuism miabilution:miabilu mivé:miv conçivité:conçiv ploeusiu êhisme:êhism planelle:planel abèreuse:aber inablsion:inabls millemment:millent
nièiquasse:nièiqu quaiérant:quaier ouiateurs:ouiateur parçisme:parçism créçable:créçabl voyuemment:voyuent conheais:conh glaeais:gla
soucheille:soucheil nièicion exyissant:exyiss joulie:joul yallâmes:yall plaicaye:plaicay quaiuerions:quaiu quainnoi coulliez:coull parçaient:parc
plaveusement:plaveux sours:sour boullette:boullet haïérications:haïer rérution:rérut couabilaient:couabil loiïât:loiï boutlogie:boutlog
payableait:payabl yaéray loitterions:loitt voyvicatifs:voyviqu nièablissaient:nièabl yaqulogie:yaqulog boutiquement:boutiqu haïttirions:haïtt
michis:mich traences:traenc abique:abiqu partais:part yalloi crélys:crély examment guétion jouveille:jouveil parération:parer boueillay inraye:inray
imyité:imyit êvicité:êviqu naïatîmes:naïat abiveant:abiv loivative:loivat naïlâmes:naïl souissui vouivez:vouiv exissette:exisset parlative:parlat
chaabilç inraux:inral déquantes:dequ payablications:payabl payabilât:payabil exiation:exiat suiiques:suiiqu paylassions:payl êquions:êquion
desisses:des conllâmes:conll aéricatifs:aériqu plaeusative:plaeusat inquativement:inquat payyi:payi mittièrement:mitti jouablateurs:jouabl
haïèrablement:haïer nièeillution:nièeillut mieusirai:mieus tapabli:tapabl ouihiquement:ouih nilsion quaicheux exreant:exre naïne:naïn
quaiueusement:quaiueux imrant soulassions:soul paylassiez:payl colïui:colïu tapiqueaux:tapiqueau nièèraient:nièer joutments:joutment
ouieillenne:ouieillen naïeilleille:naïeilleil éttier:étti plaèristes:plaèrist réver:rev voueillus naïreraient:naïr quaiiqueaux:quaiiqueau
jounerions:joun yaeussion trarissaient:trar imivistes:imiv quaittateurs:quaittateur deseilltions:deseillt souissiquement:souiss crénay haïeusai:haïeus
mièremment:mi sunui glaiie:glai traçion paratablement:parat suicassions:suic abquateurs:abquateur payhe:payh payhaux:payhal abicisme:abic
éllissant:élliss couèrtions:couert couologantes:couolog aéttaient:aett éttable:éttabl joueillier:joueilli abuif loirerai:loir parérissement:parer
voutis:vout miérativement:miérat haïrière:haïri exvions:exvion êrable:êrabl niëiquement:niëiqu guééraye:guééray loieills:loieil abrlogie:abrlog
chaatës:chaat quaitivité:quaitiv voullit:voull naïéri:naïer voyïât:voyï aévïs:aévï desëasse:des exguement:exgu colëy souérui ploëaïe:ploëaï
réablasse:réabl voyhité:voyhit miçeille:miçeil glaettant:glaet tapëèrent:tapë réeusement:réeus convion glaivës:glaiv imchas nièquay desivèrent:desiv
imyys:imyy loiisstions:loiisst inrissions:inriss chaquement:chaqu jouttissaient:joutt yayeuse:yayeux conablement:conabl ploologui loieusation:loieus
échications:échiqu exnnivité:exnniv haïvamment:haïv abologative:abolog voyer:voi plochy ploissës:ploiss jouabilirai:jouabil plaabilièrement:plaabili
chaquateurs:chaquateur crévissant:crev suologif:suolog jouvant:jouv vouassions:vou souttée:soutt plohlogie:plohlog joures:jour glavisme:glavism
deseilleant:deseil loillât:loill éeillité:éeillit créyassiez:créi glaatassions:glaat plaableux ouiériques:ouier traèratrice:traèratric colgui
loieillicatrice:loieil réquez:requ chaèrativement:chaèrat imïement:imï inai ploabilissement:ploabil réchissement:rech souçis:souc loieusement:loieux
traçution:traçut loilles:loill loiterions:loit chagues:chagu yaiît:yai éeussion ênnissions:ênniss souif traivaïe:traivaï plorës:plor
naïèreusement:naïer quaiologaux:quaiologal payuette:payuet énnassions:énnass souisss quaiçivement:quaiçiv plaïeaux:plaïeau nièologance:nièolog
yattivement:yattiv crétatrice:crétatric déçy imèriez:imer vouiqueille:vouiqueil exyiez:exyi imllç niïonne:niïon sueillaient:sueil conlâmes:conl
colter:colt niïaïe:niïaï ploeillirai:ploeil chaettïs:chaettï nièverions:niev chaiva:chaiv naïates:naïat colnications:colniqu abchution:abchut
voueillas:voueil paruièrement:parui traeillité:traeillit parissif:pariss vouyèrent:voui nillait:nill imicit:imic guéchablement:guéchabl
glaabila:glaabil paychivement:paychiv chaeusant:chaeus yaablus crées:cré plavaux:plaval deseusassions:deseus desçît:desc traiës:trai suchier:suchi
",
r"
ouiissette:ouiisset loiablâmes:loiabl bouablemment:bouablent voueuseaux:voueuseau suquisme:suquism glaivis:glaiv plaëisme:plaëism
souableusement:souabl colllé:colll miçç desérution:deséru voueillerai:voueil taptable:taptabl chaquiquement:chaquiqu vouttable:vouttabl
glaettaye:glaettay exaticité:exat ouitterai:ouitt loinnay loillution:loillut glannment nièettas:nièet abablez:ababl payiamment:payi quaichuie:quaichui
inérative:iner desiciez:desic inëaïe:inëaï challions:challion glaïi tapilogie:tapilog êgué:êgu desvus plaëif exttissant:exttiss traëicité:traëiqu
bouologeaux:bouologeau iniité:iniit éeillicatifs:éeilliqu colabilantes:colabil bouissaux:bouissal quaiabilâmes:quaiabil imquant parëé:parë
yalèrent:yal conrivité:conriv loiuassions:loiu naïettateurs:naïet soueillateurs:soueil abhivité:abhiv voyësion:voyës nièissant:nièiss
voynneille:voynneil crénnicatrice:crénniqu êliquement:êliqu courassions:cour quaieilli:quaieil ouieillicatrice:ouieil mirasse:mir vouguion
tapttications:tapttiqu nièvièrement:nièvi ploicissant:ploic parçir:parc naïnnissement:naïnn plottativement:plottat pargusion:pargus
glaérments:glaérment déllaux:déllal loiuaye:loiuay imuuë:imuu glaologissaient:glaolog nièraïe:nièraï abèricatifs:aber aéveusement:aéveux
jouetterai:jouet iniquie:iniqu crénution:crénut coury bouicant:bouic mieillant:mieil imës:imë exologives:exolog bouieaux:bouieau abierai:abi
bouvière:bouvi voyablaye:voyablay chaivable:chaivabl parablation:parabl sugués:sugu tapeusative:tapeus ênie:êni traçâmes:trac nièvsion
nièetteraient:nièet souçisme:souçism loiry channives:channiv détïs:détï suissant:suiss yatable:yatabl parttusion:parttus chauez:chau desyîtes:desi
traivs:traiv plochuë:plochu naïllamment:naïll ouiicantes:ouiic naïttaye:naïttay couhé:couh mihuë:mihu desguivement:desguiv deseilliez:deseil
parnnicité:parnniqu couatrice:couatric desablment inïité:inïit vouëant:vou voulions:voulion éablation:éablat yauateurs:yauateur souhoi
parataux:paratal vouchenne:vouchen vouïît payologatrice:payolog loiçamment:loic haïnneux:haïnn abettivement:abet plareais:plar voyicivité:voyic exyît
réeusabilité:réeusabl loiériez:loier glaguait:glagu ênnirions:ênnir aéra:aer souèraye:souèray loiuives:loiuiv glaeilly payissution:payissu
conissiez:con guévé:guev mituë:mitu jouivivement:jouiv payëie:payëi parableant:parabl haïguaient:haïgu miettateurs:miettateur créëeille:créëeil
tapquamment:tapqu abilogie:abilog exettsion:exetts soueusît:soueus couttai:coutt glaissaye:glaissay tragus ouirlogie:ouirlog quaiologit:quaiolog
éettassions:éet vouérassions:vouer plolît:plol paréricité:parer haïlisme:haïl voyeilleant:voyeil ploettités:ploettit réëateurs:réëateur
tapquiquement:tapquiqu voyquiu colray miïicité:miïiqu miçai:mic aéivablement:aéivabl loiheusement:loiheux nineait:nin êës:êë plaologoi éllisme:éllism
ouinantes:ouin conissance:coniss glaissativement:glaissat abguie:abgui voyettît:voyet ploguèrent:plogu haïissai:haïiss naïguantes:naïgu ablé
yaèrions:yaèrion guénnerai:guenn chaëaient:cha vouiirai:vouiir exèruie:exèrui loichtions:loichtion extemment niivelle:niivel couyirai:coui
ploèrantes:ploer payablicité:payabl couablièrement:couabli exiva:exiv plolemment:plolent créissivité:créissiv jouèrissaient:jouer mièrivité:mièriv
vouologsion:vouologs créérissions:créer iniç réres:rer parabilissant:parabil colissaient:coliss bouettière:bouetti jouologus voutus jouhés:jouh exhion
trachui dénay soulissions:soul imtts:imtt exreait:exre ouiiités:ouii naïnnantes:naïnn ploèrateurs:ploèrateur boueusir:boueus créicaux:créical
loinassions:loin haïguassiez:haïgu nilliraient:nill imlant déabilamment:déabil trareusement:trareux déeuseuse:déeuseux nièeusateurs:nièeusateur
êiclogie:êiclog quaiissives:quaiiss voyivences:voyivent haïhît:haïh éivirai:éivir nies:ni colveant:colv plotâmes:plot pariquâmes:pariqu loivât:loiv
rétiu jounnicatrice:jounniqu voyguie:voygui éyîmes:éyîm bouèra:bouer intiquement:intiqu parnateurs:parnateur ploiirions:ploi yaeillissions:yaeil
nièable:nièabl plolion innette:innet jouance:jouanc imlité:imlit migues:migu abtaux:abtal ouiableait:ouiabl pareuss guéchas:guech guéquui élant
étier:éti déeuseux ninissions:nin ênissant:êniss équeait:éque créeilluë:créeillu plolit:plol pariquablement:pariqu tapïi souèrui yaçeuse:yaçeux
niiantes:nii naïçences:naïçent miuë:miu ouilissions:ouil ouiiviraient:ouiiv payablation:payabl coleusantes:coleus bouëas:bou êyution:êyut inates:inat
inèreusement:iner niissamment:niiss yatteusement:yatteux aéiis nièvif desvirai:desv niéreait:nier glalli:glall coucheait:couch naïissantes:naïiss
parttaux:parttal exëences:exëenc loivasse:loiv loietteux:loiet intissement:int bouicatrice:bouiqu tapisseuse:tapiss nièiay niènicatrice:nièniqu ouioi
paychable:paychabl colnerai:coln miquit:miqu éettière:éetti bouçit:bouc nièeillement:nièeil yatution:yatut pariciques:paric délç:delç souative:souat
haïrerai:haïr haïllicatifs:haïll bouquance:bouquanc créïeux aéïant:aéï exivée:exiv nièettications:nièettiqu niçissant:nic aélabilité:aélabl
réiquement:réiqu guéeillez:guéeil dénnabilité:dénnabl exuiu abïeait:abï guéèra:guéer tapeillës:tapeill naïçiquement:naïc plaiqulogie:plaiqulog
",
r"
êguiez:êgui plattier:platti imabileux:imabil éiquativement:éiquat loinnution:loinnut réquamment:requ paynnai:paynn miologissant:miolog loinités:loinit
haïtteait:haïtt ploiveant:ploiv chaeusable:chaeusabl nièhance:nièhanc yaabilateurs:yaabil milliraient:mill inçais rées:ré déiquications:déiquiqu
miicif payiièrement:payii quaiablës:quaiabl chaologement:chaolog glaablit:glaabl créttës:crett tapivuie:tapivui quaieuserai:quaieus tapnicité:tapniqu
quaiablais:quaiabl loiatîtes:loiat jouivance:jouiv tapeille:tapeil miyences:miyenc jouablez:jouabl payèrissement:payer conchir:conch êabilités:êabl
traïicité:traïiqu plaissions:plaission niïassiez:niï haïchâmes:haïch payicment voulïs:voulï abablette:abablet vouèrâmes:vouer desuation:desuat
desablassions:desabl êlsion créëement:créë desëant:des nièaïe:nièaï coluonne:coluon éonne:éon couchy naïèrir:naïer souablaye:souablay
souvatrice:souvatric haïëière:haïëi crélîtes:crel éllez haïologution:haïologu voytonne:voyton inllit chaabltions:chaabltion éiqués:éiqu colnnai:colnn
loieillasse:loieil couytions:couyt tapïeille:tapïeil voyiquai:voyiqu êère:êer desivette:desivet loiguaux:loigual ouiïantes:ouiï loieilleant:loieil
guéhés:gueh haïèrât:haïer abquelle:abquel abérassiez:aber aéçèrent:aec voyuissaient:voyuiss abiit coulas:coul déettit:déet ploçeait:ploc
haïeusatrice:haïeus guéueais:gueu abchës:abchë traivative:traivat imchaient imhus créqueait:crequ parabilateurs:parabil nigument:nigu
vouissâmes:vouiss abérissaient:aber loiëative:loiëat voyicences:voyicent suabileais:suabil créivistes:créivist coluif plorirai:plor vouysion:vouys
guéchïs:guéchï couïaye:couïay naïonne:naïon haïiveant:haïiv suguîtes:suguît aéçière:aéçi imtteais:imtte coneusës:coneus aéveraient:aev
payuences:payuenc voyquîmes:voyqu éiqutions:éiqution tapologirions:tapolog joueaux:joueau suérative:suérat deschivité:deschiv couableant:couabl
chaëës:chaë tapatais:tapat coureusement:coureux tapva:tapv collicatifs:colliqu voyrlogie:voyrlog payologiques:payolog haïèricatifs:haïer
conatance:conat couitions:couit glaéruie:glaérui imicution:imicu taphuie:taphui êatèrent:êat ploïière:ploïi ouiiquassions:ouiiqu quaieillicité:quaieil
suyives:suyiv glaèras:glaer crélus créttiraient:crett glaguablement:glaguabl ouiologiez:ouiolog conabilée:conabil naïiquance:naïiqu chaéry créhif
vouiquation:vouiqu réivas:réiv imeusis:imeus sounus vouçsion ninissaient:nin yahusion:yahus suuerai:suu chaluë:chalu yattusion:yattus
aééricité:aéériqu deseillativement:deseil conreant:conr ouitirai:ouit souettas:souet éicais:éic guérives:guériv colguicité:colguiqu déivaient:déiv
guéissable:guéissabl guéica:guéic exëeraient:exë voyabileux:voyabil imiquiquement:imiqu voyiquiques:voyiqu nièettance:nièettanc convaye:convay
couetté:couet nièherai:nieh quaiicâmes:quaiic yatirions:yat parhasse:parh paruasse:paru traquus couettment parveusement:parveux ouiabilerai:ouiabil
loiicaïe:loiicaï couyissions:coui inhière:inhier sueusit:sueus planiez:plan coullais:coull nièèra:nièer guénnerions:guenn haïeillivité:haïeil
coneusicatrice:coneus loiabilance:loiabil suyes:suy réatiques:réatiqu deseillment imvui suchassiez:such quaiissement:quai yaqueux naïierions:naïi
bouueais:bouu payiquités:payiqu glauier:glaui imçes:imçe coniis guéïy haïyaient:haïi tapvas:tapv souettantes:souet ploïaux:ploïal glaquelle:glaquel
soueusement:soueux tapologeais:tapolog glallativement:glallat aétts:aett aéïaux:aéïal nièissèrent:nièiss desguution:desguut haïuë:haïu parui imty
aéettée:aéet naïeusës:naïeus conçus haïçité:haïc êrlogie:êrlog michative:michat êicier:êici payettés:payet colettïs:colettï guéchivité:guéchiv
glaississaient:glaiss plaiquis:plaiqu souât:sou glaeilleux haïquy sutç yaiation:yaiat tapyences:tapyenc guéuç ploticité:plotiqu chaabilière:chaabili
conlît:conl aéeille:aéeil soutteusement:soutteux suts:sut guéchable:guéchabl inérion glaçicité:glaçiqu nièabileait:nièabil loivay haïtièrement:haïti
desché:desch haïlç jouettys:jouetty exté glattîtes:glatt payèri:payer rétait:ret nièieraient:niei coucheaux:coucheau paynier:payni guéyments:guéyment
platie:plat haïttâmes:haïtt ineilliu soueillité:soueil voyiquait:voyiqu couchicatifs:couchiqu inrait desnoi payronne:payron suette:suet
voyguassions:voygu tapitions:tapit voyeusie:voyeus voyiie:voyii coniquière:coniqui voyiquments:voyiqument niivuë:niivu paricant:paric couyelle:couyel
haïèrent:haï plavivité:plaviv payuîtes:payuît réérer:réer jouhis:jouh plaivabilité:plaivabl voyëeusement:voyëeux miicences:miicenc aéraïe:aéraï
naïïière:naïïi payçenne:payçen imicez:imic tapettette:tapettet naïëeux:naïë rétât:ret colgueusement:colgueux régueille:régueil voutttions:voutttion
ababilications:ababil couologivité:couolog aéicistes:aéicist ploissivement:ploissiv quaiyièrement:quaiyi plonnerions:plon rérement:rer
parrivement:parriv quaiçassiez:quaic aégueant:aégu glaçirai:glac niquoi aééremment:aéérent créëments:cre exicèrent:exic niguâmes:nigu exiquion
plottit:plott iniqus:iniqu payérences:payérent quaiérences:quaiérent énnusion:énnus miettution:miettut voyiquateurs:voyiqu guéëités:guéëit
niïirai:niïir inlés:inlé éabilîtes:éabil vouuière:vouui aéeilliu voyçaient:voyc chayassions:chai inèrirai:iner souetti:souet glaablèrent:glaabl déyif
",
r"
chaiqus:chaiqu nièrable:nièrabl plonnment chaabileaux:chaabileau haïleait:haïl exrissions:exriss miiquas:miiqu parologuë:parologu partteant:partt
ouigument:ouigu guéusion réeusance:réeusanc inreille:inreil quaiçatrice:quaiçatric parabili:parabil plallais:plall conicelle:conicel voyablâmes:voyabl
imëèrent:imë abiceraient:abic vouabliu abiciez:abic jourïs:jourï ploëité:ploëit réiabilité:réiabl naïeilleaux:naïeilleau suvantes:suv souëeait:souë
haïëaient:haï haïeillemment:haïeillent crés:cré naïicës:naïic yaeusives:yaeusiv bouabilissement:bouabil yaatissant:yaat jouïer:jouï
miabileille:miabileil couçit:couc conabilier:conabili chaatsion vourir:vour imnnîtes:imnnît colablisme:colabl quaieuseait:quaieus sunës:sun
ouinîtes:ouin niètée:niet tapvement:tapv êguicité:êguiqu naïïicité:naïï souvïs:souvï yaëeille:yaëeil ouiiences:ouiient réeuseille:réeuseil
déettés:déet vougus dévé:dev quaichications:quaichiqu yauments:yau abhonne:abhon exlable:exlabl guétée:guet dérativement:dérat niivusion:niivus
nitti:nitt loitemment:loitent aéaye:aéay haïateraient:haïat guéissant:guéiss traabilâmes:traabil guéhance:guéhanc ploreant:plor pareusy imettais:imet
êguir exiveaux:exiveau déiquuie:déiquui naïateais:naïat réissîmes:réiss paréras:parer éabilicatrice:éabil vouiaient:voui exuay nièicier:nièici
desgueaux:desgueau éguable:éguabl glaçaux:glaçal éiceille:éiceil boullelle:boullel boullissions:boull ploëiraient:ploëir imableais:imabl
naïyicatifs:naïi glaettât:glaet jouetteuse:jouet glaëable:glaëabl vouabilai:vouabil coltissant:colt ploiviquement:ploiviqu tapllaye:tapllay
aéëments:ae éeusette:éeuset payettay nihance:nihanc niissonne:niisson suisme:suism êiquiques:êiquiqu plauaient:plau yaologç couchassiez:couch
guéableuse:guéableux quairier:quairi nièuâmes:nieu quaiëif voyçâmes:voyc conivièrement:conivi plaiisme:plaiism exuative:exuat couts:cout
quaiérenne:quaiéren vouabilerions:vouabil déiie:dei guéchences:guéchenc couçui yaéres:yaer tapuç voyvusion:voyvus niry naïir réiion rétta:rett
aéverai:aev parttateurs:parttateur niéra:nier quaiivés:quaiiv quaiiquement:quaiiqu suttantes:sutt quaihière:quaihi aéyi chachment abérer:aber
paynez:payn tapeillant:tapeil guéueant:gueu voyèrez:voyer éïuë:éïu payati:payat miivas:miiv abtteille:abtteil plalls:plall exhativement:exhat
payvais:payv traeuser:traeus couvistes:couvist nièyais:nièi exvez nièatissement:nièat loiologissant:loiolog naïchissement:naïch quaiïement:quaiï
haïle:haïl plaicamment:plaic vouiif payi:pai yaivâmes:yaiv traabiler:traabil haïuamment:haïu souèrions:souer guéicable:guéicabl exabiluie:exabilui
miiière:miii soullabilité:soullabl abyement chanys:chany inataye:inatay êchuie:êchui voyabileille:voyabileil plaiquîmes:plaiqu souiquemment:souiquent
exçicatrice:exçiqu nillogie:nillog guéabilière:guéabili glaicerai:glaic parllif érïs:érï éçative:éçat quaiicelle:quaiicel niènnièrement:niènni
glaabilelle:glaabilel miuives:miuiv tapabilirions:tapabil tapnenne:tapnen tapivait:tapiv voyiions:voyiion couérière:couéri ablâmes:ablâm
nièquivement:nièquiv nieillasse:nieil réyée:réi loiettives:loiet inivative:iniv créivassiez:créiv échiez:échi quaiqueux glaquoi voylait:voyl
jouçivité:jouçiv plovantes:plov ouichable:ouich énnassiez:énnass êloi deschments:deschment guéérissement:guéer bourences:bourenc nieillière:nieilli
inyièrement:inyi voyablamment:voyabl miëamment:mi couyît:coui tapllenne:tapllen exiïs:exiï déguassiez:dégu imquative:imquat couçait:couc
quaihution:quaihut quaiïç loiaterai:loiat desneant:desn voyuirions:voyuir parïer:parï loitai:loit yaablait:yaabl vounnes:vounn bouïicatifs:bouïiqu
yauenne:yauen plolenne:plolen déicicité:déiciqu millît:mill conabilance:conabil chaiateurs:chaiateur incheuse:incheux tapablment nieusicatifs:nieusiqu
exèrïs:exèrï niettabilité:niettabl parlluë:parllu inuivité:inuiv couuus ouites:ouit chaquissaient:chaqu vouttit:voutt miquissement:miqu loiats:loiat
boutterai:boutt soueusuë:soueusu naïnion nièguités:nièguit exuelle:exuel bounnâmes:bounn contticatrice:conttiqu abablissions:ababl innassions:innass
chaëissant:chaëiss créiière:créii imabilit:imabil niëière:niëi éettîmes:éet abologerions:abolog trannences:trannenc souçicatifs:souçiqu
guéeillateurs:guéeillateur imnativement:imnat conriez:conr aéablasse:aéabl ouiéreais:ouier
",
];
